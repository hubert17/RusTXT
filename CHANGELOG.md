# Changelog

All notable changes to RusTXT are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html). Release notes that
accompany each GitHub Release live in `docs/releases/<version>.md`.

## [Unreleased]

## [0.7.8] - 2026-12-19

### Fixed

- Fixed macOS `SIGABRT` crash when scrolling long text in `tiny-skia` (`IntSize::to_int_rect` unwrap on `None`) by routing `draw_pixmap` calls through `draw_pixmap_safe` with checked bounds and viewport culling, rejecting non-finite or out-of-range glyph positions, passing `None` instead of `Some(f32::INFINITY)` to `cosmic_text::Buffer::set_size`, and hardening `iced_graphics`, `iced_tiny_skia`, and `iced_widget` against non-finite and degenerate values.
- Fixed disappearing horizontal scrollbar thumb by reading live post-layout `scroll_metrics()` in `EditorScrollbar` and estimating unshaped line widths in `O(1)` inside `content_width`.
- Silenced the macOS-only `Message::Titlebar` dead-code warning with `#[cfg(not(target_os = "macos"))]`.

### Changed

- Added a best-effort panic hook that writes crash details to `~/.cache/rustxt/crash.log` (platform cache directory).
- Reused `SwashCache` on `iced_tiny_skia::text::Pipeline` and kept a stable stack slot for the editor bottom fade overlay.

## [0.7.7] - 2026-12-19

### Changed

- Used the native macOS title bar while keeping the Windows-style in-app menu bar.
- Tightened menu hot paths.
- Updated `README.md` with current features, unsigned run instructions, and build commands.

## [0.7.6] - 2026-12-18

### Fixed

- Fixed crash when toggling Word wrap on/off with lazy-loaded inactive tabs, and guarded `Editor::highlight` and `set_scroll_position` against uncached layouts, out-of-range scroll lines, and stale horizontal offsets.
- Fixed top-of-document overscroll bounce when wheeling up at `scroll == 0`, clamped `editor_top_offset` against negative vertical offsets, and made no-op upward wheel at the top zero-work.
- Fixed residual ghost text pixels in the `12 px` top-inset strip on `iced_tiny_skia` partial redraws by reporting finite `clip_bounds` for `Text::Editor` damage and culling.
- Fixed vertical scrollbar jitter and full-line snapping by enabling smooth sub-line dragging, estimating unshaped wrapped lines in `O(1)`, latching thumb geometry during drags, and deduplicating unchanged move events.

### Changed

- Kept the standard arrow cursor while hovering or dragging editor scrollbars instead of switching to grab/crosshair cursors.
- Skipped redundant selection-range and search-position scans on pure scroll messages.

## [0.7.5] - 2026-12-18

### Changed

- Notepad-style scrollable top editor padding: keeps a `12 px` top inset when scrolled to the very top (`scroll == 0`) via `TextEditor::top_offset` and collapses smoothly to flush `0 px` once scrolled, with zero re-layout cost.
- Updated top Find-bar overlap detection for the dynamic `top_offset` and adjusted the Linux `menu-bar-seam` regression check to match flush scrolled text.

## [0.7.4] - 2026-12-18

### Added

- Full-height **Left** tab sidebar with an 8 px overflow bottom fade, paired with a single-line responsive status bar inside the editor pane that progressively hides lower-priority right items when narrow.
- Notepad-style attached **Top** folder tabs with reversed surface colors matching the menu bar/editor below, `<` / `>` strip scroll chevrons on overflow, `Ctrl+PageUp` / `Ctrl+PageDown` tab cycling, and automatic reveal of off-screen active tabs on editor clicks, cursor moves, typing, and cross-tab Find.
- Scrollable menus and bottom-clamped submenus for short windows, with O(1) menu height computation.

### Changed

- Restored window title bar prefix to `RusTXT` and updated the About dialog heading to `RusTXT fork by Gabs`.

### Fixed

- Opening menus or dialogs no longer resets Top or Left tab scroll positions back to zero.

## [0.7.3] - 2026-12-18

### Added

- Cross-tab search (**All tabs**) with debounced re-scanning on large documents, accurate `N of total` indexing across tab switches, and active-tab-scoped `Replace all`.
- Interactive status bar controls: clickable `Ln X, Col Y` (**Go to line**), live selection character count, word and character counts, clickable zoom reset (`100%`), and clickable `Unix (LF)` / `Windows (CRLF)` line-ending toggle.
- Selected-text pre-fill when opening Find (`Ctrl+F`) or Replace (`Ctrl+H`), plus automatic bottom-right docking of the Find/Replace overlay whenever the active match overlaps the top band.
- Windows default `monospace` font set to **Consolas**.

### Changed

- Full performance overhaul: release `lto = "fat"` and `panic = "abort"`, O(1) incremental edit fast paths and word/character counts, deferred SHA-256 fingerprinting, lazy inactive tab loading, zero-clone history serialization, batched SQLite transactions, and event-driven config/inbox watchers with zero idle ticks.
- Adaptive Find/Replace bar layout, widened default window (`780 × 540`), widened menus with `Wrapping::None`, revised spring-binder app icon wired into window settings, and **RusTXT Gabs** branding in the window title bar and About dialog.

### Fixed

- Double-click word selection and triple-click line selection reporting full bounds in vendored `iced_graphics`, plus `Search::locate_all` index tracking across tabs.

## [0.7.2] - 2026-12-16

### Added

- Draggable tab reordering for both **Top** (horizontal) and **Left** (vertical) tab bars:
  - Live gliding drag follows the pointer along the tab strip while neighboring tabs smoothly slide into place and settle on release.
  - Pressing an inactive tab activates it immediately and detaches into a drag after moving past a small threshold, leaving close button clicks and middle-click close unaffected.
  - Forgiving axis-locked dragging with `Esc` or window unfocus cancelling back to the original order, edge auto-scrolling when the tab strip overflows, and SQLite session persistence of the reordered tabs.

## [0.7.1] - 2026-12-16

### Added

- Native `.txt` (`text/plain` / `public.plain-text`) file associations and **Open With** support across macOS, Linux, and Windows.
- macOS `CFBundleDocumentTypes` registration in `Info.plist`, native `application:openURLs:` delegate hook for Finder **Open With**, double-clicks, and Dock drops, and `-psn_*` LaunchServices argument filtering.
- In-app **File associations** section in **Settings**:
  - **macOS**: queries and sets RusTXT as the default editor for `.txt` via `NSWorkspace` / `UTType` when running from `RusTXT.app`.
  - **Linux**: checks desktop entry availability and queries/sets the `text/plain` default via `xdg-mime`.
  - **Windows**: opt-in per-user `HKCU` registry registration (`Register`, `Unregister`, and `Default Apps` shortcut) plus an embedded application icon in `rustxt.exe`.
- `macos-app` target in `Makefile` for local ad-hoc signed `.app` bundle builds.

### Changed

- Opening a file via **Open With**, double-click, Dock drop, CLI, single-instance forwarding, or **File → Open** replaces a lone blank, untouched `Untitled` tab instead of leaving an extra empty tab behind, and unminimizes and focuses the window.

## [0.7.0] - 2026-12-15

### Added

- Draggable left tab sidebar (`window.tab_position = "left"`) ordered newest at
  top to oldest at bottom, with visual `Ctrl+Tab` cycling, double-click divider
  reset (`220 px`, clamped to `200–420 px`), dynamic tab title truncation, and
  session-persisted width.
- Live first-line preview titles for untitled/unsaved notes in tabs, tooltips,
  and the window title (`RusTXT — …`), while saved files display their filename
  with extension.
- Instant light/dark theme toggle button built into the tab header/sidebar.
- Optional hidden menu bar (`window.menu_bar = false`) with a compact `⋮`
  context-style menu popup for `File`, `Edit`, `View`, and `Settings`.
- Lightweight macOS client-side title bar (with native traffic lights) so
  `RusTXT — ` renders bold while the document title stays regular weight.

### Changed

- Left tabs (`window.tab_position = "left"`) and hidden menu bar
  (`window.menu_bar = false`) are now the defaults on all platforms.
- Window title format changed to `RusTXT — <title>` (`*` before the document
  title when dirty).
- About dialog links to both the GitHub repository and latest release page
  (`https://github.com/hubert17/RusTXT`).
- Dependencies: `toml` 1.1, `rusqlite` 0.40 (bundled SQLite 3.53), `sha2` 0.11,
  `rfd` 0.17. The content fingerprint is hex-encoded by hand because `sha2`
  0.11 no longer formats digests directly; the output is unchanged.
- Cargo resolver 3, so `cargo update` keeps the lockfile within the declared
  minimum Rust version (1.88) instead of pulling crates that need a newer
  compiler.

### Fixed

- `ConfigWatcher` no longer leaks its background thread and OS watcher handle
  when dropped, and advances watches across multi-level nested directory
  creation.
- Print HTML files and their cache directory are created owner-only (`0600` /
  `0700` on Unix) directly from creation rather than tightening permissions
  after writing.
- Reopening a closed file that is already open in another tab focuses the
  existing tab (or preserves closed dirty drafts with a notice) instead of
  creating duplicate tabs; discarding an earlier tab keeps the active tab index
  aligned.
- Zero-match `Replace all` and no-op bulk edits leave selection, clean state,
  and undo history untouched.
- `Alt+F/E/V/S` menu shortcuts match with Caps Lock on, macOS shortcut labels
  show `Option` and `Cmd`, modal keyboard guards cover error dialogs and extra
  shortcuts, and status-bar column counting checks UTF-8 character boundaries.

## [0.6.0] - 2026-10-14

### Removed

- The GTK frontend (`crates/rustxt-gtk`, the `rustxt` binary of 0.4.x) and its
  documentation. The last revision that contains it is tagged `v0.4.1-gtk`.
- The in-app updater in `rustxt-core`. The About dialog only links to the
  releases page; the app never downloads or replaces its own executable.

### Changed

- Undo and redo step through typed words instead of single characters: a run of
  characters typed without a space or line break is one undo step.
- The `ci.yml` and `iced.yml` workflows are merged into one CI workflow, and
  `make check` runs exactly the gates CI runs.
- The recovery database (`session.db`) is created with mode `0600` on Unix.
- Lone CR line endings are normalised to LF when a file is loaded; CRLF files
  are still preserved as CRLF.
- Files larger than 64 MiB and non-regular files (devices, FIFOs, directories)
  are refused with an error instead of being loaded.
- *Discard changes and close* also deletes the note's undo history from the
  recovery database, not only its snapshot.

### Added

- `CHANGELOG.md`, `SECURITY.md`, `CONTRIBUTING.md`, `.editorconfig`, a bug
  report issue template, a pull request template, and `docs/configuration.md`.
- `tools/iced-regressions-e2e.py`, run by `make e2e`: end-to-end checks for
  the behaviours fixed after exploratory testing (word-wise undo, zoom
  surviving the config watcher, all unopenable startup paths reported,
  read-only files, the menu-bar seam, long tab titles).
- `tools/iced-golden-e2e.py` (`make goldens`): golden screenshots of five UI
  states at 100 % and 125 % scale, compared in CI against `tools/goldens/`
  and refreshed with the `update_goldens` workflow input.

### Fixed

- Tab inserts a tab character instead of moving keyboard focus.
- Deleting, pasting or replacing text that spans hundreds of lines (such as
  select-all then Delete, or Replace all in a large file) took seconds to
  minutes because the editor removed lines one at a time; the buffer is now
  rebuilt in one pass. A 4.6 MB select-all delete went from 63 s to 1 s.
- Saving no longer replaces a read-only file through the atomic rename; it is
  refused with a message suggesting Save As.
- Zooming with the keyboard or wheel was reverted by the configuration watcher
  echoing the app's own save; in-flight settings now survive that reload.
- Several files failing to open at startup showed only the last error; all of
  them are listed, each named.
- An invalid theme name in the configuration is reported instead of silently
  falling back.
- Storage failures such as a full disk say what they mean for unsaved drafts.
- Long tab titles are truncated on one line instead of wrapping.
- The first visible editor line painted over the menu bar and became bold after
  partial redraws.

## [0.5.0] - 2026-09-10

### Changed

- RusTXT uses Iced on Linux, Windows, and macOS. GTK is no longer required by the
  released editor. Linux, Windows (portable ZIP, C runtime included, unsigned),
  and macOS (Apple Silicon and Intel, ad-hoc signed, not notarized) packages are
  built by the release workflow.
- Restored the familiar tabs, menus, grouped Settings, and compact Find/Replace
  panel in the Iced interface; menus are drawn in the window on every platform.
- Printing opens a local print view in the default browser.

### Added

- Readable, opaque tooltips explaining every Find/Replace button.
- Native startup smoke tests covering Unicode filenames, single-instance
  forwarding, and recovery on all four CI platforms; Linux real-window
  editing/recovery and hover-rendering end-to-end tests; clean-container
  installation tests for the Arch, Debian, and Fedora packages.

### Fixed

- Menu and dialog darkening during hover redraws, including at fractional display
  scaling (vendored `iced_tiny_skia` shadow clipping fix).

### Preserved

- Recovery snapshots, undo history, cursor and scroll positions, safe saves, and
  Arabic/English editing from the 0.4.x releases. The recovery database and
  configuration are shared with 0.4.x; close the old version before starting
  0.5.0.

[Unreleased]: https://github.com/hubert17/RusTXT/compare/v0.7.7...HEAD
[0.7.7]: https://github.com/hubert17/RusTXT/compare/v0.7.6...v0.7.7
[0.7.2]: https://github.com/hubert17/RusTXT/compare/v0.7.1...v0.7.2
[0.7.1]: https://github.com/hubert17/RusTXT/compare/v0.7.0...v0.7.1
[0.7.0]: https://github.com/hubert17/RusTXT/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/tsubaie/RusTXT/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/tsubaie/RusTXT/compare/v0.4.1...v0.5.0
