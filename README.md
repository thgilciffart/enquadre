<div align="center">
  <img src=".github/assets/enquadre-logo.png" width="128" height="128" alt="enquadre logo">
  <h1>enquadre</h1>
  <p>a fast, offline screenshot tool for windows, macos and linux that refuses to turn into a bloated suite.</p>
  <p>
    <a href="https://github.com/Microck/enquadre/releases/latest"><picture><source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/github/release/Microck/enquadre.svg?variant=secondary&amp;size=xs&amp;logo=false&amp;mode=dark"><img src="https://shieldcn.dev/github/release/Microck/enquadre.svg?variant=secondary&amp;size=xs&amp;logo=false&amp;mode=light" alt="release"></picture></a>
    <a href="https://github.com/Microck/enquadre/releases"><picture><source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/github/downloads/Microck/enquadre.svg?variant=secondary&amp;size=xs&amp;logo=false&amp;mode=dark"><img src="https://shieldcn.dev/github/downloads/Microck/enquadre.svg?variant=secondary&amp;size=xs&amp;logo=false&amp;mode=light" alt="total downloads"></picture></a>
    <a href="https://github.com/Microck/enquadre/actions/workflows/release.yml"><picture><source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/github/ci/Microck/enquadre.svg?workflow=release.yml&amp;branch=main&amp;variant=secondary&amp;size=xs&amp;logo=false&amp;mode=dark"><img src="https://shieldcn.dev/github/ci/Microck/enquadre.svg?workflow=release.yml&amp;branch=main&amp;variant=secondary&amp;size=xs&amp;logo=false&amp;mode=light" alt="ci status"></picture></a>
    <a href="LICENSE"><picture><source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/github/license/Microck/enquadre.svg?variant=secondary&amp;size=xs&amp;logo=false&amp;mode=dark"><img src="https://shieldcn.dev/github/license/Microck/enquadre.svg?variant=secondary&amp;size=xs&amp;logo=false&amp;mode=light" alt="license"></picture></a>
  </p>
  <p>
    <a href="https://enquadre.micr.dev/">website</a> ·
    <a href="https://enquadre.micr.dev/docs/">docs</a> ·
    <a href="https://enquadre.micr.dev/benchmarks/">benchmarks</a> ·
    <a href="https://github.com/Microck/enquadre/releases/latest">releases</a> ·
    <a href="CHANGELOG.md">changelog</a>
  </p>
</div>

---

## how it works

1. **freeze the screen** with `Ctrl+PrtSc` (windows), `Cmd+Shift+1` (macos), or `Ctrl+Shift+F9` (linux X11).
2. **snap or drag** a window, inner pane, or custom region, then nudge by 1 px with arrow keys.
3. **copy, save, or annotate** with arrows, text, redaction, numbered steps, spotlight, and mesh frames.
4. **copy text offline** with `Ctrl+Shift+C` using system ocr or optional PaddleOCR.

turn on **quick copy** or **quick save** in settings to finish on mouse release with no floating bar, or try the interactive preview on [enquadre.micr.dev](https://enquadre.micr.dev/).

## benchmarks

measured with default settings on one machine per platform. windows uses the 0.1.11 candidate. macos and linux use the verified 4 december performance candidate. see [benchmarks](https://enquadre.micr.dev/benchmarks/) for all 13 windows tools, methodology, and raw runs.

| platform | capture | first press | idle ram | download | next fastest / lightest |
| --- | --- | --- | --- | --- | --- |
| windows | **59.3 ms** | **89.2 ms** | **1.2 MiB** | **1.87 MB** | ksnip (`120.6 ms`) / snow shot (`5.4 MiB`) |
| macos | **37.2 ms** | **65.4 ms** | **13.3 MiB** | **2.0 MB** | shottr (`53.3 ms`) / cleanshot x (`54.0 MiB`) |
| linux | **60.25 ms** | **87.0 ms** | **6.5 MiB** | **3.68 MB** | ksnip (`137.4 ms`) / flameshot (`25.9 MiB`) |

## why it stays light

- **plain native tray.** runs with no ui framework loaded, so windows idle memory stays at 1.2 MiB.
- **separate gpui editor.** starts only when you annotate and exits on close so nothing stays in ram.
- **offline by default.** no account, no cloud drive, and no telemetry. direct installs check `enquadre.micr.dev/latest.json` daily and can install verified updates in place (disable in settings; package managers skip it).
- **finished scope.** updates fix bugs, cut latency or footprint, and add small quality-of-life refinements instead of growing into a 500 MB recorder or cloud suite.

## install

download from [releases](https://github.com/Microck/enquadre/releases/latest) (verified by `SHA256SUMS.txt`, with scoop and homebrew manifests attached).

| platform | packages | default shortcut |
| --- | --- | --- |
| windows 10/11 (x64, arm64) | installer (`-Setup.exe`, no admin) or portable `.zip` | `Ctrl+PrtSc` |
| macos 12+ (arm64, x64) | `.dmg` (signed and notarized) | `Cmd+Shift+1` |
| linux (amd64, arm64) | AppImage, Flatpak, or `.tar.xz` | `Ctrl+Shift+F9` (X11) |

- **macos.** grant screen recording permission in the first-launch welcome window.
- **linux.** needs a statusnotifieritem tray host. on wayland, bind `Enquadre --capture` in desktop keyboard settings ([linux docs](https://enquadre.micr.dev/docs/linux/)).

## after capture

run any shell command after a copy or save in **settings...** or `settings.txt`:

```text
after curl -s -F file=@{file} https://example.com/upload
```

`{file}` expands to the quoted image path. if the command prints a url, enquadre copies that link instead of the image.

## shortcuts and settings

| mode | key | action |
| --- | --- | --- |
| capture | `Ctrl+C` / `enter` | copy (`Cmd+C` on macos) / focused action (copy by default) |
| capture | `arrows` / `Shift+arrows` | move or resize by 1 px (`Ctrl`: 10 px) |
| capture | `r` / `w` / `m` / `c` | last region, window snap, magnifier, copy pixel hex |
| editor | `1-9` / `s` / `n` / `i` | switch annotation tools and color picker |
| editor | `Ctrl+Shift+C` | copy text (ocr) |

full shortcut lists live in the [capture](https://enquadre.micr.dev/docs/capture/) and [editor](https://enquadre.micr.dev/docs/editor/) docs. plain-text `settings.txt` lives in `%LOCALAPPDATA%\Enquadre` (windows), `~/Library/Application Support/Enquadre` (macos), or `~/.config/Enquadre` (linux).

## reporting bugs

open a [bug report](https://github.com/Microck/enquadre/issues/new/choose) and fill in the form. the one thing that makes a bug fixable is the debug log: quit enquadre, start it again with `--debug` (`Enquadre --debug --capture` if a Wayland shortcut starts your captures), reproduce the problem, and attach `debug.jsonl` from the settings folder above. it records timings, event names, image sizes and file paths, never screenshots or clipboard content.

## build from source

```bash
git clone https://github.com/Microck/enquadre.git
cd enquadre
cargo build --release --locked
```

use `--profile dist` for release sizing. windows needs the msvc toolchain and windows sdk; linux needs gpui system libraries and a one-line `xattr` patch ([build guide](https://enquadre.micr.dev/docs/building/)).

## credits and license

editor layout inspired by [edit.here](https://github.com/opencoredev/edit.here) (mit). icons from [hugeicons](https://hugeicons.com) free icons (mit); capture sounds from [cuelume](https://github.com/danielwh2/cuelume) (mit); inter and [ioskeley mono](https://github.com/ahatem/IoskeleyMono/releases/tag/v2.2.0) fonts under the sil open font license.

copyright (c) 2026 Microck. licensed under the [GNU Affero General Public License, version 3 only](LICENSE). third-party components keep their own licenses.
