//! Always-visible thick editor scrollbar widget for vertical and horizontal scrolling.

use crate::style::{Colors, Resolver};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::widget::text_editor;
use iced::{mouse, window, Border, Element, Event, Length, Rectangle, Size, Theme};

pub const TRACK_THICKNESS: f32 = 14.0;
const THUMB_THICKNESS: f32 = 10.0;
const TRACK_PADDING: f32 = 2.0;
const MIN_THUMB_LENGTH: f32 = 28.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, Copy)]
struct DragSession {
    grab_offset: f32,
    thumb_len: f32,
    last_fraction: f32,
}

#[derive(Default)]
struct DragState {
    drag: Option<DragSession>,
}

/// Computes `(start_px, len_px)` in track-local coordinates, or `None` when
/// the content fits inside the viewport so the thumb stays hidden on the track.
pub fn thumb_geometry(
    offset: f32,
    viewport: f32,
    content: f32,
    track_len: f32,
) -> Option<(f32, f32)> {
    if !offset.is_finite()
        || !viewport.is_finite()
        || !content.is_finite()
        || !track_len.is_finite()
        || content <= viewport + 0.5
        || viewport <= 0.0
        || track_len <= TRACK_PADDING * 2.0
    {
        return None;
    }
    let usable = track_len - TRACK_PADDING * 2.0;
    let thumb_len = ((viewport / content) * usable).clamp(MIN_THUMB_LENGTH.min(usable), usable);
    let max_offset = (content - viewport).max(0.0);
    let fraction = if max_offset > 0.0 {
        (offset / max_offset).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let start = TRACK_PADDING + fraction * (usable - thumb_len);
    Some((start, thumb_len))
}

fn pointer_fraction(pos: f32, grab_offset: f32, thumb_len: f32, track_len: f32) -> f32 {
    let range = (track_len - TRACK_PADDING * 2.0 - thumb_len).max(1.0);
    ((pos - grab_offset - TRACK_PADDING) / range).clamp(0.0, 1.0)
}

fn should_publish_drag_fraction(last: f32, next: f32) -> bool {
    (next - last).abs() > 1e-4 || (next == 0.0 && last != 0.0) || (next == 1.0 && last != 1.0)
}

pub fn corner_style(colors: Colors) -> iced::widget::container::Style {
    iced::widget::container::Style {
        background: Some(colors.chrome.into()),
        ..Default::default()
    }
}

pub struct EditorScrollbar<'a, Message> {
    axis: Axis,
    content: &'a text_editor::Content,
    colors: Resolver<'a>,
    on_scroll_to: Box<dyn Fn(f32) -> Message + 'a>,
    on_wheel: Box<dyn Fn(f32) -> Message + 'a>,
}

impl<'a, Message> EditorScrollbar<'a, Message> {
    pub fn new(
        axis: Axis,
        content: &'a text_editor::Content,
        colors: Resolver<'a>,
        on_scroll_to: impl Fn(f32) -> Message + 'a,
        on_wheel: impl Fn(f32) -> Message + 'a,
    ) -> Self {
        Self {
            axis,
            content,
            colors,
            on_scroll_to: Box::new(on_scroll_to),
            on_wheel: Box::new(on_wheel),
        }
    }

    fn metrics(&self) -> (f32, f32, f32) {
        let m = self.content.scroll_metrics();
        match self.axis {
            Axis::Vertical => (m.scroll_lines, m.visible_lines, m.total_lines),
            Axis::Horizontal => (m.scroll_x, m.viewport_width, m.content_width),
        }
    }

    fn track_len(&self, bounds: Rectangle) -> f32 {
        match self.axis {
            Axis::Vertical => bounds.height,
            Axis::Horizontal => bounds.width,
        }
    }

    fn thumb_rect(&self, bounds: Rectangle) -> Option<Rectangle> {
        let (offset, viewport, content) = self.metrics();
        let (start, len) = thumb_geometry(offset, viewport, content, self.track_len(bounds))?;
        Some(match self.axis {
            Axis::Vertical => Rectangle {
                x: bounds.x + (bounds.width - THUMB_THICKNESS) * 0.5,
                y: bounds.y + start,
                width: THUMB_THICKNESS,
                height: len,
            },
            Axis::Horizontal => Rectangle {
                x: bounds.x + start,
                y: bounds.y + (bounds.height - THUMB_THICKNESS) * 0.5,
                width: len,
                height: THUMB_THICKNESS,
            },
        })
    }

    fn axis_coord(&self, point: iced::Point, bounds: Rectangle) -> f32 {
        match self.axis {
            Axis::Vertical => point.y - bounds.y,
            Axis::Horizontal => point.x - bounds.x,
        }
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for EditorScrollbar<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<DragState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(DragState::default())
    }

    fn size(&self) -> Size<Length> {
        match self.axis {
            Axis::Vertical => Size::new(Length::Fixed(TRACK_THICKNESS), Length::Fill),
            Axis::Horizontal => Size::new(Length::Fill, Length::Fixed(TRACK_THICKNESS)),
        }
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let size = self.size();
        layout::atomic(limits, size.width, size.height)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;

        let bounds = layout.bounds();
        let colors = self.colors.get(theme);

        renderer.fill_quad(
            Quad {
                bounds,
                ..Quad::default()
            },
            colors.chrome,
        );

        let divider = match self.axis {
            Axis::Vertical => Rectangle {
                width: 1.0,
                ..bounds
            },
            Axis::Horizontal => Rectangle {
                height: 1.0,
                ..bounds
            },
        };
        renderer.fill_quad(
            Quad {
                bounds: divider,
                ..Quad::default()
            },
            colors.border.scale_alpha(0.35),
        );

        if let Some(thumb) = self.thumb_rect(bounds) {
            let drag = tree.state.downcast_ref::<DragState>();
            let alpha = if drag.drag.is_some() {
                0.62
            } else if cursor.is_over(thumb) {
                0.45
            } else {
                0.28
            };
            renderer.fill_quad(
                Quad {
                    bounds: thumb,
                    border: Border {
                        radius: (THUMB_THICKNESS * 0.5).into(),
                        ..Border::default()
                    },
                    ..Quad::default()
                },
                colors.foreground.scale_alpha(alpha),
            );
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<DragState>();

        match event {
            Event::Window(window::Event::Unfocused) => {
                if state.drag.take().is_some() {
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position_in(bounds) {
                    let track_len = self.track_len(bounds);
                    let (offset, viewport, content) = self.metrics();
                    if let Some((start, len)) = thumb_geometry(offset, viewport, content, track_len)
                    {
                        let coord = match self.axis {
                            Axis::Vertical => pos.y,
                            Axis::Horizontal => pos.x,
                        };
                        let (grab, last_fraction) = if coord >= start && coord <= start + len {
                            let grab = coord - start;
                            (grab, pointer_fraction(coord, grab, len, track_len))
                        } else {
                            let centered = len * 0.5;
                            let fraction = pointer_fraction(coord, centered, len, track_len);
                            shell.publish((self.on_scroll_to)(fraction));
                            (centered, fraction)
                        };
                        state.drag = Some(DragSession {
                            grab_offset: grab,
                            thumb_len: len,
                            last_fraction,
                        });
                        shell.request_redraw();
                        shell.capture_event();
                    }
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some(drag) = state.drag.as_mut() {
                    if let Some(point) = cursor.position() {
                        let coord = self.axis_coord(point, bounds);
                        let fraction = pointer_fraction(
                            coord,
                            drag.grab_offset,
                            drag.thumb_len,
                            self.track_len(bounds),
                        );
                        if should_publish_drag_fraction(drag.last_fraction, fraction) {
                            drag.last_fraction = fraction;
                            shell.publish((self.on_scroll_to)(fraction));
                        }
                        shell.capture_event();
                    }
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.drag.take().is_some() {
                    shell.request_redraw();
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) if cursor.is_over(bounds) => {
                let amount = match (self.axis, delta) {
                    (Axis::Vertical, mouse::ScrollDelta::Lines { y, .. }) => {
                        if y.abs() > 0.0 {
                            y.signum() * -(y.abs() * 4.0).max(1.0)
                        } else {
                            0.0
                        }
                    }
                    (Axis::Vertical, mouse::ScrollDelta::Pixels { y, .. }) => -y / 4.0,
                    (Axis::Horizontal, mouse::ScrollDelta::Lines { x, y }) => {
                        let primary = if x.abs() > 0.0 { *x } else { *y };
                        -primary * 32.0
                    }
                    (Axis::Horizontal, mouse::ScrollDelta::Pixels { x, y }) => {
                        if x.abs() > 0.0 {
                            -x
                        } else {
                            -y
                        }
                    }
                };
                if amount.abs() > 0.0 {
                    shell.publish((self.on_wheel)(amount));
                    shell.capture_event();
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        mouse::Interaction::None
    }
}

impl<'a, Message: 'a> From<EditorScrollbar<'a, Message>>
    for Element<'a, Message, Theme, iced::Renderer>
{
    fn from(scrollbar: EditorScrollbar<'a, Message>) -> Self {
        Element::new(scrollbar)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_hides_when_content_fits_and_clamps_minimum_length() {
        assert_eq!(thumb_geometry(0.0, 20.0, 20.0, 400.0), None);
        assert_eq!(thumb_geometry(0.0, 20.0, 12.0, 400.0), None);
        assert_eq!(thumb_geometry(f32::NAN, 20.0, 100.0, 400.0), None);
        assert_eq!(thumb_geometry(0.0, f32::INFINITY, 100.0, 400.0), None);
        assert_eq!(thumb_geometry(0.0, 20.0, f32::NAN, 400.0), None);
        assert_eq!(thumb_geometry(0.0, 20.0, 100.0, f32::INFINITY), None);

        let (start_top, len) = thumb_geometry(0.0, 10.0, 100.0, 400.0).unwrap();
        assert_eq!(start_top, TRACK_PADDING);
        assert!((len - 39.6).abs() < 0.01);

        let (start_end, len_end) = thumb_geometry(90.0, 10.0, 100.0, 400.0).unwrap();
        assert!((start_end + len_end - (400.0 - TRACK_PADDING)).abs() < 0.01);

        let (_, min_len) = thumb_geometry(0.0, 1.0, 10000.0, 400.0).unwrap();
        assert_eq!(min_len, MIN_THUMB_LENGTH);
    }

    #[test]
    fn drag_fraction_is_monotonic_with_frozen_thumb_len() {
        let track_len = 400.0;
        let thumb_len = 48.0;
        let grab_offset = 16.0;
        let mut prev = 0.0_f32;
        for step in 0..=40 {
            let pos = step as f32 * 10.0;
            let next = pointer_fraction(pos, grab_offset, thumb_len, track_len);
            assert!(next >= prev && (0.0..=1.0).contains(&next));
            prev = next;
        }
        assert_eq!(prev, 1.0);
        assert!(!should_publish_drag_fraction(0.5, 0.50001));
        assert!(should_publish_drag_fraction(0.5, 0.501));
        assert!(should_publish_drag_fraction(0.00005, 0.0));
        assert!(should_publish_drag_fraction(0.99995, 1.0));
    }
}
