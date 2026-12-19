#![allow(missing_docs)]
#![cfg_attr(docsrs, feature(doc_cfg))]
pub mod window;

mod engine;
mod layer;
mod primitive;
mod settings;
mod text;

#[cfg(feature = "image")]
mod raster;

#[cfg(feature = "svg")]
mod vector;

#[cfg(feature = "geometry")]
pub mod geometry;

use iced_debug as debug;
pub use iced_graphics as graphics;
pub use iced_graphics::core;

pub use layer::Layer;
pub use primitive::Primitive;
pub use settings::Settings;

#[cfg(feature = "geometry")]
pub use geometry::Geometry;

use crate::core::renderer;
use crate::core::{
    Background, Color, Font, Pixels, Point, Rectangle, Size, Transformation,
};
use crate::engine::Engine;
use crate::graphics::Viewport;
use crate::graphics::compositor;
use crate::graphics::text::{Editor, Paragraph};

/// A [`tiny-skia`] graphics renderer for [`iced`].
///
/// [`tiny-skia`]: https://github.com/RazrFalcon/tiny-skia
/// [`iced`]: https://github.com/iced-rs/iced
#[derive(Debug)]
pub struct Renderer {
    default_font: Font,
    default_text_size: Pixels,
    layers: layer::Stack,
    engine: Engine, // TODO: Shared engine
}

impl Renderer {
    pub fn new(default_font: Font, default_text_size: Pixels) -> Self {
        Self {
            default_font,
            default_text_size,
            layers: layer::Stack::new(),
            engine: Engine::new(),
        }
    }

    pub fn layers(&mut self) -> &[Layer] {
        self.layers.flush();
        self.layers.as_slice()
    }

    pub fn draw(
        &mut self,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: &mut tiny_skia::Mask,
        viewport: &Viewport,
        damage: &[Rectangle],
        background_color: Color,
    ) {
        let scale_factor = viewport.scale_factor();

        self.layers.flush();

        for &damage_bounds in damage {
            let damage_bounds = damage_bounds * scale_factor;

            let Some(damage_rect) = tiny_skia::Rect::from_xywh(
                damage_bounds.x,
                damage_bounds.y,
                damage_bounds.width,
                damage_bounds.height,
            ) else {
                continue;
            };
            let path = tiny_skia::PathBuilder::from_rect(damage_rect);

            pixels.fill_path(
                &path,
                &tiny_skia::Paint {
                    shader: tiny_skia::Shader::SolidColor(engine::into_color(
                        background_color,
                    )),
                    anti_alias: false,
                    blend_mode: tiny_skia::BlendMode::Source,
                    ..Default::default()
                },
                tiny_skia::FillRule::default(),
                tiny_skia::Transform::identity(),
                None,
            );

            for layer in self.layers.iter() {
                let Some(layer_bounds) =
                    damage_bounds.intersection(&(layer.bounds * scale_factor))
                else {
                    continue;
                };

                engine::adjust_clip_mask(clip_mask, layer_bounds);

                if !layer.quads.is_empty() {
                    let render_span = debug::render(debug::Primitive::Quad);
                    for (quad, background) in &layer.quads {
                        self.engine.draw_quad(
                            quad,
                            background,
                            Transformation::scale(scale_factor),
                            pixels,
                            clip_mask,
                            layer_bounds,
                        );
                    }
                    render_span.finish();
                }

                if !layer.primitives.is_empty() {
                    let render_span = debug::render(debug::Primitive::Triangle);

                    for group in &layer.primitives {
                        let Some(group_bounds) = (group.clip_bounds()
                            * scale_factor)
                            .intersection(&layer_bounds)
                        else {
                            continue;
                        };

                        engine::adjust_clip_mask(clip_mask, group_bounds);

                        for primitive in group.as_slice() {
                            self.engine.draw_primitive(
                                primitive,
                                Transformation::scale(scale_factor)
                                    * group.transformation(),
                                pixels,
                                clip_mask,
                                group_bounds,
                            );
                        }

                        engine::adjust_clip_mask(clip_mask, layer_bounds);
                    }

                    render_span.finish();
                }

                if !layer.images.is_empty() {
                    let render_span = debug::render(debug::Primitive::Image);

                    for image in &layer.images {
                        self.engine.draw_image(
                            image,
                            Transformation::scale(scale_factor),
                            pixels,
                            clip_mask,
                            layer_bounds,
                        );
                    }

                    render_span.finish();
                }

                if !layer.text.is_empty() {
                    let render_span = debug::render(debug::Primitive::Image);

                    for group in &layer.text {
                        for text in group.as_slice() {
                            self.engine.draw_text(
                                text,
                                Transformation::scale(scale_factor)
                                    * group.transformation(),
                                pixels,
                                clip_mask,
                                layer_bounds,
                            );
                        }
                    }

                    render_span.finish();
                }
            }
        }

        self.engine.trim();
    }
}

impl core::Renderer for Renderer {
    fn start_layer(&mut self, bounds: Rectangle) {
        self.layers.push_clip(bounds);
    }

    fn end_layer(&mut self) {
        self.layers.pop_clip();
    }

    fn start_transformation(&mut self, transformation: Transformation) {
        self.layers.push_transformation(transformation);
    }

    fn end_transformation(&mut self) {
        self.layers.pop_transformation();
    }

    fn fill_quad(
        &mut self,
        quad: renderer::Quad,
        background: impl Into<Background>,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_quad(quad, background.into(), transformation);
    }

    fn reset(&mut self, new_bounds: Rectangle) {
        self.layers.reset(new_bounds);
    }

    fn allocate_image(
        &mut self,
        _handle: &core::image::Handle,
        callback: impl FnOnce(Result<core::image::Allocation, core::image::Error>)
        + Send
        + 'static,
    ) {
        #[cfg(feature = "image")]
        #[allow(unsafe_code)]
        // TODO: Concurrency
        callback(self.engine.raster_pipeline.load(_handle));

        #[cfg(not(feature = "image"))]
        callback(Err(core::image::Error::Unsupported));
    }
}

impl core::text::Renderer for Renderer {
    type Font = Font;
    type Paragraph = Paragraph;
    type Editor = Editor;

    const ICON_FONT: Font = Font::with_name("Iced-Icons");
    const CHECKMARK_ICON: char = '\u{f00c}';
    const ARROW_DOWN_ICON: char = '\u{e800}';
    const ICED_LOGO: char = '\u{e801}';
    const SCROLL_UP_ICON: char = '\u{e802}';
    const SCROLL_DOWN_ICON: char = '\u{e803}';
    const SCROLL_LEFT_ICON: char = '\u{e804}';
    const SCROLL_RIGHT_ICON: char = '\u{e805}';

    fn default_font(&self) -> Self::Font {
        self.default_font
    }

    fn default_size(&self) -> Pixels {
        self.default_text_size
    }

    fn fill_paragraph(
        &mut self,
        text: &Self::Paragraph,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();

        layer.draw_paragraph(
            text,
            position,
            color,
            clip_bounds,
            transformation,
        );
    }

    fn fill_editor(
        &mut self,
        editor: &Self::Editor,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_editor(editor, position, color, clip_bounds, transformation);
    }

    fn fill_text(
        &mut self,
        text: core::Text,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_text(text, position, color, clip_bounds, transformation);
    }
}

impl graphics::text::Renderer for Renderer {
    fn fill_raw(&mut self, raw: graphics::text::Raw) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_text_raw(raw, transformation);
    }
}

#[cfg(feature = "geometry")]
impl graphics::geometry::Renderer for Renderer {
    type Geometry = Geometry;
    type Frame = geometry::Frame;

    fn new_frame(&self, bounds: Rectangle) -> Self::Frame {
        geometry::Frame::new(bounds)
    }

    fn draw_geometry(&mut self, geometry: Self::Geometry) {
        let (layer, transformation) = self.layers.current_mut();

        match geometry {
            Geometry::Live {
                primitives,
                images,
                text,
                clip_bounds,
            } => {
                layer.draw_primitive_group(
                    primitives,
                    clip_bounds,
                    transformation,
                );

                for image in images {
                    layer.draw_image(image, transformation);
                }

                layer.draw_text_group(text, clip_bounds, transformation);
            }
            Geometry::Cache(cache) => {
                layer.draw_primitive_cache(
                    cache.primitives,
                    cache.clip_bounds,
                    transformation,
                );

                for image in cache.images.iter() {
                    layer.draw_image(image.clone(), transformation);
                }

                layer.draw_text_cache(
                    cache.text,
                    cache.clip_bounds,
                    transformation,
                );
            }
        }
    }
}

impl graphics::mesh::Renderer for Renderer {
    fn draw_mesh(&mut self, _mesh: graphics::Mesh) {
        log::warn!("iced_tiny_skia does not support drawing meshes");
    }

    fn draw_mesh_cache(&mut self, _cache: iced_graphics::mesh::Cache) {
        log::warn!("iced_tiny_skia does not support drawing meshes");
    }
}

#[cfg(feature = "image")]
impl core::image::Renderer for Renderer {
    type Handle = core::image::Handle;

    fn load_image(
        &self,
        handle: &Self::Handle,
    ) -> Result<core::image::Allocation, core::image::Error> {
        self.engine.raster_pipeline.load(handle)
    }

    fn measure_image(
        &self,
        handle: &Self::Handle,
    ) -> Option<crate::core::Size<u32>> {
        self.engine.raster_pipeline.dimensions(handle)
    }

    fn draw_image(
        &mut self,
        image: core::Image,
        bounds: Rectangle,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_raster(image, bounds, clip_bounds, transformation);
    }
}

#[cfg(feature = "svg")]
impl core::svg::Renderer for Renderer {
    fn measure_svg(
        &self,
        handle: &core::svg::Handle,
    ) -> crate::core::Size<u32> {
        self.engine.vector_pipeline.viewport_dimensions(handle)
    }

    fn draw_svg(
        &mut self,
        svg: core::Svg,
        bounds: Rectangle,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_svg(svg, bounds, clip_bounds, transformation);
    }
}

impl compositor::Default for Renderer {
    type Compositor = window::Compositor;
}

impl renderer::Headless for Renderer {
    async fn new(
        default_font: Font,
        default_text_size: Pixels,
        backend: Option<&str>,
    ) -> Option<Self> {
        if backend.is_some_and(|backend| {
            !["tiny-skia", "tiny_skia"].contains(&backend)
        }) {
            return None;
        }

        Some(Self::new(default_font, default_text_size))
    }

    fn name(&self) -> String {
        "tiny-skia".to_owned()
    }

    fn screenshot(
        &mut self,
        size: Size<u32>,
        scale_factor: f32,
        background_color: Color,
    ) -> Vec<u8> {
        let viewport = Viewport::with_physical_size(size, scale_factor);

        window::compositor::screenshot(self, &viewport, background_color)
    }
}

#[cfg(test)]
mod redraw_tests {
    use super::*;
    use crate::core::{Border, Shadow, Vector};

    #[test]
    fn shadowed_panel_partial_redraw_matches_full_render() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let size =
                Size::new((240.0 * scale) as u32, (180.0 * scale) as u32);
            let viewport = Viewport::with_physical_size(size, scale);
            let mut renderer = Renderer::new(Font::DEFAULT, Pixels(14.0));
            crate::core::Renderer::fill_quad(
                &mut renderer,
                renderer::Quad {
                    bounds: Rectangle {
                        x: 20.0,
                        y: 20.0,
                        width: 180.0,
                        height: 130.0,
                    },
                    border: Border {
                        radius: 12.0.into(),
                        ..Default::default()
                    },
                    shadow: Shadow {
                        color: Color::BLACK.scale_alpha(0.3),
                        offset: Vector::new(0.0, 2.0),
                        blur_radius: 8.0,
                    },
                    ..Default::default()
                },
                Color::from_rgb8(49, 50, 68),
            );
            let mut pixels =
                tiny_skia::Pixmap::new(size.width, size.height).unwrap();
            let mut mask =
                tiny_skia::Mask::new(size.width, size.height).unwrap();
            let background = Color::from_rgb8(30, 30, 46);
            renderer.draw(
                &mut pixels.as_mut(),
                &mut mask,
                &viewport,
                &[Rectangle::with_size(viewport.logical_size())],
                background,
            );
            let reference = pixels.data().to_vec();
            // Hover-sized damage, damage covering only the shadow, then a whole panel.
            for damage in [
                Rectangle {
                    x: 40.0,
                    y: 40.0,
                    width: 80.0,
                    height: 24.0,
                },
                Rectangle {
                    x: 12.0,
                    y: 30.0,
                    width: 8.0,
                    height: 32.0,
                },
                Rectangle {
                    x: 20.0,
                    y: 20.0,
                    width: 180.0,
                    height: 130.0,
                },
            ] {
                for frame in 0..8 {
                    renderer.draw(
                        &mut pixels.as_mut(),
                        &mut mask,
                        &viewport,
                        &[damage],
                        background,
                    );
                    let mismatch = pixels
                        .data()
                        .iter()
                        .zip(&reference)
                        .position(|(a, b)| a != b);
                    assert!(
                        mismatch.is_none(),
                        "partial redraw changed pixel {:?} at scale {scale}, frame {frame}, damage {damage:?}",
                        mismatch.map(|i| (
                            i / 4 % size.width as usize,
                            i / 4 / size.width as usize
                        ))
                    );
                }
            }
        }
    }

    #[test]
    fn scrolled_editor_text_stays_inside_its_bounds() {
        use crate::core::text::{self, Editor as _, LineHeight, Wrapping};

        let text = "fdfdffgh\n".repeat(40);
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let size =
                Size::new((240.0 * scale) as u32, (180.0 * scale) as u32);
            let viewport = Viewport::with_physical_size(size, scale);
            let mut renderer = Renderer::new(Font::DEFAULT, Pixels(14.0));
            let text_bounds = Rectangle {
                x: 12.0,
                y: 60.0,
                width: 200.0,
                height: 100.0,
            };
            let mut editor = graphics::text::Editor::with_text(&text);
            editor.update(
                text_bounds.size(),
                Font::MONOSPACE,
                Pixels(14.0),
                LineHeight::default(),
                Wrapping::None,
                &mut text::highlighter::PlainText,
            );
            // Half a line past line 3, so the first laid-out line straddles the top edge.
            editor.set_scroll_position(3, 9.0, 0.0);
            crate::core::text::Renderer::fill_editor(
                &mut renderer,
                &editor,
                text_bounds.position(),
                Color::WHITE,
                text_bounds,
            );
            let mut pixels =
                tiny_skia::Pixmap::new(size.width, size.height).unwrap();
            let mut mask =
                tiny_skia::Mask::new(size.width, size.height).unwrap();
            let background = Color::from_rgb8(30, 30, 46);
            let full = Rectangle::with_size(viewport.logical_size());
            renderer.draw(
                &mut pixels.as_mut(),
                &mut mask,
                &viewport,
                &[full],
                background,
            );
            let reference = pixels.data().to_vec();
            let corner = reference[..4].to_vec();
            let row = size.width as usize * 4;
            let top = (text_bounds.y * scale) as usize * row;
            let outside =
                reference[..top].chunks(4).position(|px| px != &corner[..]);
            assert!(
                outside.is_none(),
                "editor text painted above its bounds at scale {scale}, pixel {:?}",
                outside.map(|i| (
                    i % size.width as usize,
                    i / size.width as usize
                ))
            );
            // Typing/caret blinks damage only the editor; nothing may accumulate.
            for frame in 0..8 {
                renderer.draw(
                    &mut pixels.as_mut(),
                    &mut mask,
                    &viewport,
                    &[text_bounds],
                    background,
                );
                assert!(
                    pixels.data() == &reference[..],
                    "partial editor redraw changed pixels at scale {scale}, frame {frame}"
                );
            }
        }
    }

    #[test]
    fn top_offset_transition_clears_entire_editor_clip_bounds() {
        use crate::core::text::{self, Editor as _, LineHeight, Wrapping};

        let text = "Why It Held Its Value So Well\n".repeat(20);
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let size =
                Size::new((260.0 * scale) as u32, (160.0 * scale) as u32);
            let viewport = Viewport::with_physical_size(size, scale);
            let mut renderer = Renderer::new(Font::DEFAULT, Pixels(14.0));
            let text_bounds = Rectangle {
                x: 12.0,
                y: 20.0,
                width: 220.0,
                height: 120.0,
            };
            let mut editor = graphics::text::Editor::with_text(&text);
            editor.update(
                text_bounds.size(),
                Font::MONOSPACE,
                Pixels(14.0),
                LineHeight::default(),
                Wrapping::None,
                &mut text::highlighter::PlainText,
            );

            let background = Color::from_rgb8(30, 30, 46);
            let full = Rectangle::with_size(viewport.logical_size());

            // Frame 1: scrolled down 10 px inside line 0, with top_offset = 2 px.
            crate::core::Renderer::reset(&mut renderer, full);
            editor.set_scroll_position(0, 10.0, 0.0);
            crate::core::text::Renderer::fill_editor(
                &mut renderer,
                &editor,
                Point::new(text_bounds.x, text_bounds.y + 2.0),
                Color::WHITE,
                text_bounds,
            );

            let mut pixels =
                tiny_skia::Pixmap::new(size.width, size.height).unwrap();
            let mut mask =
                tiny_skia::Mask::new(size.width, size.height).unwrap();
            renderer.draw(
                &mut pixels.as_mut(),
                &mut mask,
                &viewport,
                &[full],
                background,
            );
            let corner = pixels.data()[..4].to_vec();
            let previous_layers = renderer.layers().to_vec();

            // Frame 2: scrolled back to top (0, 0.0), with full top_offset = 12 px.
            crate::core::Renderer::reset(&mut renderer, full);
            editor.set_scroll_position(0, 0.0, 0.0);
            crate::core::text::Renderer::fill_editor(
                &mut renderer,
                &editor,
                Point::new(text_bounds.x, text_bounds.y + 12.0),
                Color::WHITE,
                text_bounds,
            );
            let current_layers = renderer.layers().to_vec();
            let damage = Layer::damage(&previous_layers[0], &current_layers[0]);
            assert!(!damage.is_empty());

            renderer.draw(
                &mut pixels.as_mut(),
                &mut mask,
                &viewport,
                &damage,
                background,
            );

            // The entire top 12 px band (y = 20..32) must match the background color.
            let width = size.width as usize;
            let band_top = (text_bounds.y * scale).ceil() as usize;
            let band_bottom = ((text_bounds.y + 12.0) * scale).floor() as usize;
            let x_start = (text_bounds.x * scale).ceil() as usize;
            let x_end =
                ((text_bounds.x + text_bounds.width) * scale).floor() as usize;
            for py in band_top..band_bottom {
                for px in x_start..x_end {
                    let idx = (py * width + px) * 4;
                    assert_eq!(
                        &pixels.data()[idx..idx + 4],
                        &corner[..],
                        "residual ghost pixel at ({px}, {py}), scale {scale}"
                    );
                }
            }
        }
    }

    #[test]
    fn rtl_paragraph_with_infinite_bounds_does_not_panic() {
        use crate::core::alignment;
        use crate::core::text::{
            self, Alignment, LineHeight, Paragraph as _, Shaping, Wrapping,
        };

        let size = Size::new(320, 120);
        let viewport = Viewport::with_physical_size(size, 2.0);
        let mut pixels =
            tiny_skia::Pixmap::new(size.width, size.height).unwrap();
        let mut mask = tiny_skia::Mask::new(size.width, size.height).unwrap();
        let full = Rectangle::with_size(viewport.logical_size());
        let background = Color::from_rgb8(30, 30, 46);

        for align_x in [Alignment::Left, Alignment::Center, Alignment::Right] {
            let mut renderer = Renderer::new(Font::DEFAULT, Pixels(14.0));
            let paragraph = graphics::text::Paragraph::with_text(text::Text {
                content: "مرحبا بالعالم",
                bounds: Size::INFINITE,
                size: Pixels(14.0),
                line_height: LineHeight::default(),
                font: Font::DEFAULT,
                align_x,
                align_y: alignment::Vertical::Top,
                shaping: Shaping::Advanced,
                wrapping: Wrapping::None,
            });
            crate::core::text::Renderer::fill_paragraph(
                &mut renderer,
                &paragraph,
                Point::new(10.0, 10.0),
                Color::WHITE,
                full,
            );
            renderer.draw(
                &mut pixels.as_mut(),
                &mut mask,
                &viewport,
                &[full],
                background,
            );
        }
    }

    #[test]
    fn extreme_and_non_finite_text_positions_do_not_panic() {
        use crate::core::text::{self, Editor as _, LineHeight, Wrapping};
        use std::sync::Arc;

        let size = Size::new(240, 120);
        let viewport = Viewport::with_physical_size(size, 2.0);
        let mut pixels =
            tiny_skia::Pixmap::new(size.width, size.height).unwrap();
        let mut mask = tiny_skia::Mask::new(size.width, size.height).unwrap();
        let full = Rectangle::with_size(viewport.logical_size());
        let background = Color::from_rgb8(30, 30, 46);

        let mut editor = graphics::text::Editor::with_text("hello world\n");
        editor.update(
            Size::new(200.0, 100.0),
            Font::MONOSPACE,
            Pixels(14.0),
            LineHeight::default(),
            Wrapping::None,
            &mut text::highlighter::PlainText,
        );
        editor.set_scroll_position(0, 0.0, 3e9);

        let raw_buf = Arc::new(editor.buffer().clone());

        for pos in [
            Point::new(f32::INFINITY, 0.0),
            Point::new(f32::NEG_INFINITY, 0.0),
            Point::new(f32::NAN, f32::NAN),
            Point::new(3e9, -3e9),
            Point::new(-3e9, 3e9),
        ] {
            let mut renderer = Renderer::new(Font::DEFAULT, Pixels(14.0));
            crate::core::text::Renderer::fill_editor(
                &mut renderer,
                &editor,
                pos,
                Color::WHITE,
                full,
            );
            graphics::text::Renderer::fill_raw(
                &mut renderer,
                graphics::text::Raw {
                    buffer: Arc::downgrade(&raw_buf),
                    position: pos,
                    color: Color::WHITE,
                    clip_bounds: full,
                },
            );
            renderer.draw(
                &mut pixels.as_mut(),
                &mut mask,
                &viewport,
                &[full],
                background,
            );
        }
    }

    #[test]
    fn degenerate_quads_and_clip_bounds_do_not_panic() {
        use crate::core::{Background, Border, Gradient, Radians};

        let size = Size::new(200, 100);
        let viewport = Viewport::with_physical_size(size, 1.0);
        let mut pixels =
            tiny_skia::Pixmap::new(size.width, size.height).unwrap();
        let mut mask = tiny_skia::Mask::new(size.width, size.height).unwrap();
        let full = Rectangle::with_size(viewport.logical_size());
        let background = Color::from_rgb8(30, 30, 46);
        let mut renderer = Renderer::new(Font::DEFAULT, Pixels(14.0));

        // Zero-height linear gradient
        let gradient = Gradient::Linear(
            crate::core::gradient::Linear::new(Radians(0.0))
                .add_stop(0.0, Color::BLACK)
                .add_stop(1.0, Color::WHITE),
        );
        crate::core::Renderer::fill_quad(
            &mut renderer,
            renderer::Quad {
                bounds: Rectangle {
                    x: 10.0,
                    y: 10.0,
                    width: 100.0,
                    height: 0.0,
                },
                ..Default::default()
            },
            Background::Gradient(gradient),
        );

        // Sub-pixel non-simple border (width < 1.0 triggers Pixmap::new(0, 0))
        crate::core::Renderer::fill_quad(
            &mut renderer,
            renderer::Quad {
                bounds: Rectangle {
                    x: 10.0,
                    y: 20.0,
                    width: 0.4,
                    height: 0.4,
                },
                border: Border {
                    color: Color::WHITE,
                    width: 0.4,
                    radius: 0.1.into(),
                },
                ..Default::default()
            },
            Color::BLACK,
        );

        // Non-finite quad bounds
        crate::core::Renderer::fill_quad(
            &mut renderer,
            renderer::Quad {
                bounds: Rectangle {
                    x: f32::NAN,
                    y: f32::INFINITY,
                    width: 10.0,
                    height: 10.0,
                },
                ..Default::default()
            },
            Color::WHITE,
        );

        renderer.draw(
            &mut pixels.as_mut(),
            &mut mask,
            &viewport,
            &[full],
            background,
        );

        // Degenerate clip mask bounds must not panic
        engine::adjust_clip_mask(
            &mut mask,
            Rectangle {
                x: f32::NAN,
                y: 0.0,
                width: 0.0,
                height: 0.0,
            },
        );
    }
}
