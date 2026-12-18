# Iced editor compatibility patches

These are the unmodified published Iced 0.14.0 `iced_graphics` 0.14.2
`iced_widget`, and 0.14.1 `iced_tiny_skia` crates, except for the changes listed below. Their MIT licenses
are included. Workspace `[patch.crates-io]` entries pin the copies reproducibly.

`iced_graphics/src/text/editor.rs`:

- Set finite initial buffer bounds before loading text. Otherwise COSMIC shapes
  every line of a file before the first window layout, using substantial memory.
- Use COSMIC's glyph-aware caret and selection geometry for Arabic/RTL text.
- Clear an existing selection when `move_to` requests a caret.
- Expose logical-line/pixel scroll position and restoration after layout.
- Report resolved word/line selection bounds in `cursor()` so double-click and triple-click selections match `selection_bounds()`.
- Run `shape_as_needed` eagerly in `move_to` when bounds are known so viewport scroll and selection geometry reflect programmatic jumps before `layout`.
- Guard `highlight` against uncached line layouts or out-of-range scroll indices during wrap/bounds changes, and clear horizontal scroll when restoring viewport with wrapping enabled.
- Ignore upward `Action::Scroll` when already at the top and normalize scroll immediately via `shape_until_scroll` when bounds are known so viewports and insets stay clamped on the same frame.
- Allow smooth sub-line offsets in `scroll_to_vertical_fraction` and estimate unshaped wrapped line counts in O(1) to prevent scrollbar drag jitter and jumps.

`iced_graphics/src/text.rs`:

- Report finite `clip_bounds` from `Text::Editor::visible_bounds` so partial-redraw damage clears glyphs painted above `position.y` during `top_offset` and pixel-scroll transitions.

`iced_widget/src/text_editor.rs`:

- Expose the default renderer's scroll position and `selection_top_y` through `Content` so RusTXT can
  preserve viewports across tab switches and restarts and detect overlap with overlays.
- Add `TextEditor::top_offset` so RusTXT can keep clean top padding at scroll 0 while letting
  scrolled text run flush to the top clip edge without triggering re-layout.

Regression tests live in `crates/rustxt-iced/src/document.rs`. Re-evaluate these
patches when updating Iced; do not drop them without running those tests and the
real UI checks. No global Cargo registry files are modified.

`iced_tiny_skia/src/engine.rs`:

- Clip shadows to the current damaged region/layer. Upstream paints them outside
  the cleared region on partial redraws, repeatedly darkening menus and dialogs.
- Include shadow extents in visibility checks and clamp shadow rasterization to
  damaged, on-screen pixels. This also avoids rebuilding a full dialog-sized
  shadow for every hovered control.
- Always clip editor text to its clip bounds and cull against `clip_bounds` rather than `position..editor.bounds`. Pixel-offset scrolling and `top_offset` make COSMIC paint partially visible glyphs above `position.y`; checking only `position..editor.bounds` or skipping the clip mask leaves residual ghost pixels in the top band on partial redraws.
- The renderer regression test compares repeated partial redraws with a full
  render at 100%, 125%, 150%, and 200% scale. Run it with:
  `cargo test -p iced_tiny_skia --lib --locked`.

The crate is formatted with its upstream rustfmt settings
(`vendor/iced_tiny_skia/rustfmt.toml`, `max_width = 80`), so a `diff -r` against
the published crate shows only the patches listed above.
