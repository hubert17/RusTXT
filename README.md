<p align="center"><img src="data/icons/com.tsubaie.rustxt.png" alt="RusTXT" width="180"></p>

# RusTXT

Fast, lightweight, recoverable plain text editor built with Rust and Iced for Linux, Windows, and macOS. Uses Iced's CPU `tiny-skia` renderer—no GTK, Electron, GPU, or browser runtime required.

## Download and install

Get prebuilt binaries from [the latest release](https://github.com/hubert17/RusTXT/releases/latest) or build from source below.

| Platform | Download and installation |
|---|---|
| Windows x64 | Extract `x86_64-windows.zip` and run `rustxt.exe` (no installer or VC++ redistributable). |
| Windows ARM64 | Extract `arm64-windows.zip` and run `rustxt.exe` (no installer or VC++ redistributable). |
| macOS Apple Silicon | Open `arm64-macos.dmg` and drag `RusTXT.app` to Applications. |
| Ubuntu / Linux x86_64 | Extract the Linux `.tar.gz` and run `./install.sh` (glibc 2.35+ / Ubuntu 22.04+, XDG portal, X11/Wayland/fontconfig libs). |

Verify downloads with `SHA256SUMS`. See [SECURITY.md](SECURITY.md) for what RusTXT stores on disk.

### Running unsigned builds

- **macOS** (ad-hoc signed, not Apple-notarized):
  1. Drag `RusTXT.app` to **Applications** and try opening it once.
  2. Open **System Settings → Privacy & Security**, scroll to **Security**, and click **Open Anyway**.
  3. Optional Terminal fallback:
     ```sh
     xattr -dr com.apple.quarantine /Applications/RusTXT.app
     ```
- **Windows** (unsigned executable):
  1. Right-click the downloaded `.zip` (before extracting) or extracted `rustxt.exe` and select **Properties**.
  2. On the **General** tab, check **Unblock** at the bottom, then click **Apply** and **OK**.
  3. If SmartScreen still prompts on first launch, click **More info → Run anyway**.
  4. Optional PowerShell fallback:
     ```powershell
     Unblock-File .\rustxt.exe
     ```

![RusTXT Iced editor](docs/screenshots/iced-editor.png)

## Features

- **Fast & lightweight:** Lazy-loaded inactive tabs, viewport-only shaping, incremental word/character counts, event-driven OS watchers with zero idle wakeups, and no GPU/GTK/browser runtime.
- **Crash-safe recovery:** Automatic SQLite snapshots every 250 ms while editing, preserving unsaved notes, undo/redo history, and cursor/scroll positions across restarts. Reopen closed tabs (`Ctrl+Shift+T`) or discard permanently.
- **Flexible tabs:** Full-height draggable left sidebar (default) or classic top folder tabs with overflow chevrons, drag-to-reorder, live first-line previews for untitled notes, and automatic active-tab reveal when editing.
- **Clean editor & scrollbars:** Scrollable `12 px` top padding that glides flush as you scroll, smooth sub-line scrollbars with native arrow cursor, word wrap, `10–500%` zoom, Arabic/RTL support, and system monospace defaults (`Consolas` on Windows).
- **Adaptive Find & Replace:** Pre-fills from selected text, auto-docks to the bottom when overlapping top matches, and supports **All tabs** search, match counting, case sensitivity, whole words, and regex.
- **Interactive status bar:** Responsive bar with clickable `Ln, Col` (Go to line), word/character counts, zoom reset, `LF`/`CRLF` toggle, and `UTF-8`.
- **Minimal chrome & themes:** Compact `⋮` menu (or optional top menu bar), one-click light/dark toggle, system/light/dark/Omarchy/custom themes with live reload, and `.txt` file associations.
- **Safe file handling:** Atomic writes, external-change detection, single-instance file forwarding, drag-and-drop opening, browser print view, and a 64 MiB file limit.

## Keyboard shortcuts

On Linux and Windows the command key is `Ctrl`; on macOS it is `Cmd` (⌘), except tab cycling (`Ctrl`). Letter shortcuts match with Caps Lock on.

| Action | Linux / Windows | macOS |
|---|---|---|
| New tab | `Ctrl+N` / `Ctrl+T` | `Cmd+N` / `Cmd+T` |
| Open… / Save / Save as… | `Ctrl+O` / `Ctrl+S` / `Ctrl+Shift+S` | `Cmd+O` / `Cmd+S` / `Cmd+Shift+S` |
| Save all / Print… | `Ctrl+Alt+S` / `Ctrl+P` | `Cmd+Option+S` / `Cmd+P` |
| Close tab / Reopen closed | `Ctrl+W` / `Ctrl+Shift+T` | `Cmd+W` / `Cmd+Shift+T` |
| Exit | `Ctrl+Q` / `Ctrl+Shift+W` | `Cmd+Q` / `Cmd+Shift+W` |
| Undo / Redo | `Ctrl+Z` / `Ctrl+Y` (`Ctrl+Shift+Z`) | `Cmd+Z` / `Cmd+Y` (`Cmd+Shift+Z`) |
| Cut / Copy / Paste / Select all | `Ctrl+X` / `C` / `V` / `A` | `Cmd+X` / `C` / `V` / `A` |
| Find… / Replace… / Go to line… | `Ctrl+F` / `Ctrl+H` / `Ctrl+G` | `Cmd+F` / `Cmd+H` / `Cmd+G` |
| Find next / previous | `F3` / `Shift+F3` | `F3` / `Shift+F3` |
| Insert time and date | `F5` | `F5` |
| Zoom in / out / reset | `Ctrl++` / `Ctrl+-` / `Ctrl+0` (`Ctrl+wheel`) | `Cmd++` / `Cmd+-` / `Cmd+0` (`Cmd+wheel`) |
| Next / previous tab | `Ctrl+Tab` / `Ctrl+Shift+Tab` (`Ctrl+PgDn/PgUp`) | `Ctrl+Tab` / `Ctrl+Shift+Tab` (`Ctrl+PgDn/PgUp`) |
| Settings… | `Ctrl+,` | `Cmd+,` |
| Open menus | `F10` or `Alt+F` / `E` / `V` / `S` | `F10` or `Option+F` / `E` / `V` / `S` |

## Configuration

RusTXT writes a commented `config.toml` on first launch and reloads edits live (`~/.config/rustxt/config.toml` on Linux/macOS, `%APPDATA%\rustxt\config.toml` on Windows).

| Key | Default | Allowed |
|---|---|---|
| `appearance.theme` | `"auto"` | `"auto"`, `"system"`, `"light"`, `"dark"`, `"omarchy"`, or custom theme name |
| `appearance.zoom` | `100` | `10`–`500` (percent, clamped) |
| `editor.word_wrap` | `true` | `true` / `false` |
| `editor.font` | `""` (system monospace) | Single family and size, e.g. `"JetBrains Mono 12"` |
| `window.status_bar` | `true` | `true` / `false` |
| `window.menu_bar` | `false` | `true` / `false` |
| `window.title_bar` | `"auto"` | `"auto"`, `"show"`, `"hide"` |
| `window.tab_position` | `"left"` | `"left"`, `"top"` |

See [docs/configuration.md](docs/configuration.md) for all config locations, `RUSTXT_DATA_DIR`, and custom theme TOML keys.

## Build from source

Quick run from source (requires a current stable Rust toolchain):

```sh
cargo run --release -p rustxt-iced -- notes.txt
```

### Windows (`rustxt.exe`)

Requires the stable Rust MSVC toolchain (`x86_64-pc-windows-msvc` or `aarch64-pc-windows-msvc`) and Visual Studio C++ Build Tools:

```powershell
cargo build --release --locked -p rustxt-iced
New-Item -ItemType Directory -Force dist\rustxt | Out-Null
Copy-Item target\release\rustxt-iced.exe dist\rustxt\rustxt.exe -Force
```

Builds `dist\rustxt\rustxt.exe` (and `target\release\rustxt-iced.exe`).

### macOS (`RusTXT.app`)

Requires a stable Rust toolchain and Xcode Command Line Tools (`xcode-select --install`):

```sh
MACOSX_DEPLOYMENT_TARGET=12.0 cargo build --release --locked -p rustxt-iced
mkdir -p dist/RusTXT.app/Contents/MacOS dist/RusTXT.app/Contents/Resources
cp target/release/rustxt-iced dist/RusTXT.app/Contents/MacOS/rustxt
cp packaging/macos/Info.plist dist/RusTXT.app/Contents/
mkdir -p target/RusTXT.iconset
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" data/icons/com.tsubaie.rustxt.png --out "target/RusTXT.iconset/icon_${size}x${size}.png"
  double=$((size * 2))
  sips -z "$double" "$double" data/icons/com.tsubaie.rustxt.png --out "target/RusTXT.iconset/icon_${size}x${size}@2x.png"
done
iconutil -c icns target/RusTXT.iconset -o dist/RusTXT.app/Contents/Resources/RusTXT.icns
codesign --force --deep --sign - dist/RusTXT.app
```

Builds `dist/RusTXT.app` ready to launch or drag to `/Applications`.

### Linux

```sh
sudo apt install build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-0 libwayland-dev libfontconfig1-dev libx11-dev libx11-xcb1 libxcursor1 libxrandr-dev libxi-dev
cargo build --release --locked -p rustxt-iced
```

Builds `target/release/rustxt-iced`.

## Development

```sh
make check   # fmt, clippy, core/editor tests, tiny-skia renderer regressions
make build   # target/release/rustxt-iced
make e2e     # Linux real-window E2E tests (Xvfb, xdotool, ImageMagick, Python 3)
```

```
crates/rustxt-core   recovery, safe file writes, configuration, themes
crates/rustxt-iced   cross-platform Iced UI
vendor/              pinned Iced editor and renderer patches (see vendor/README.md)
```

See [CONTRIBUTING.md](CONTRIBUTING.md), [CHANGELOG.md](CHANGELOG.md), and [vendor/README.md](vendor/README.md) for details.

## License

MIT. Vendored Iced components retain their upstream MIT licenses.
