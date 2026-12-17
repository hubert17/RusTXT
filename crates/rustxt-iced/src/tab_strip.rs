//! Draggable, animated tab strip widget supporting horizontal and vertical layouts.

use crate::style::Resolver;
use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::{Clipboard, Shell, Widget};
use iced::keyboard::{self, key::Named, Key};
use iced::widget::button;
use iced::{
    mouse, window, Color, Element, Event, Length, Padding, Point, Rectangle, Shadow, Size, Theme,
    Vector,
};
use std::collections::HashMap;
use std::time::Instant;

const DRAG_THRESHOLD: f32 = 5.0;
const ANIM_DURATION_SECS: f32 = 0.13;
const AUTO_SCROLL_ZONE: f32 = 40.0;
const AUTO_SCROLL_MAX_SPEED: f32 = 520.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

impl Axis {
    fn coord(self, point: Point) -> f32 {
        match self {
            Self::Horizontal => point.x,
            Self::Vertical => point.y,
        }
    }

    fn size_len(self, size: Size) -> f32 {
        match self {
            Self::Horizontal => size.width,
            Self::Vertical => size.height,
        }
    }

    fn vector(self, value: f32) -> Vector {
        match self {
            Self::Horizontal => Vector::new(value, 0.0),
            Self::Vertical => Vector::new(0.0, value),
        }
    }

    fn rect_span(self, rect: Rectangle) -> (f32, f32) {
        match self {
            Self::Horizontal => (rect.x, rect.x + rect.width),
            Self::Vertical => (rect.y, rect.y + rect.height),
        }
    }
}

struct TabMeta {
    id: String,
    doc_index: usize,
    selected: bool,
}

#[derive(Debug, Clone)]
enum DragPhase {
    Idle,
    Pending {
        source_slot: usize,
        doc_id: String,
        press_pos: Point,
        grab_offset: f32,
    },
    Dragging {
        source_slot: usize,
        target_slot: usize,
        doc_id: String,
        grab_offset: f32,
        drag_pos: f32,
        last_frame: Option<Instant>,
    },
}

#[derive(Debug, Clone, Copy)]
struct SpringOffset {
    from: f32,
    target: f32,
    start: Instant,
}

impl SpringOffset {
    fn value(self, now: Instant) -> f32 {
        let elapsed = now.saturating_duration_since(self.start).as_secs_f32();
        if elapsed >= ANIM_DURATION_SECS {
            self.target
        } else {
            let t = ease_out_cubic(elapsed / ANIM_DURATION_SECS);
            self.from + (self.target - self.from) * t
        }
    }

    fn is_animating(self, now: Instant) -> bool {
        now.saturating_duration_since(self.start).as_secs_f32() < ANIM_DURATION_SECS
            && (self.target - self.from).abs() > 0.01
    }
}

struct TabStripState {
    phase: DragPhase,
    offsets: HashMap<String, SpringOffset>,
    hovered_slot: Option<usize>,
}

impl Default for TabStripState {
    fn default() -> Self {
        Self {
            phase: DragPhase::Idle,
            offsets: HashMap::new(),
            hovered_slot: None,
        }
    }
}

pub(crate) fn ease_out_cubic(t: f32) -> f32 {
    let clamped = t.clamp(0.0, 1.0);
    1.0 - (1.0 - clamped).powi(3)
}

pub(crate) fn target_slot_for(
    drag_pos: f32,
    origin: f32,
    tab_len: f32,
    stride: f32,
    count: usize,
) -> usize {
    if count <= 1 || stride <= 0.0 {
        return 0;
    }
    let center = drag_pos + tab_len * 0.5;
    let raw = ((center - origin) / stride).floor() as isize;
    raw.clamp(0, count.saturating_sub(1) as isize) as usize
}

pub(crate) fn neighbor_target_offset(
    slot: usize,
    source_slot: usize,
    target_slot: usize,
    stride: f32,
) -> f32 {
    if source_slot < target_slot && slot > source_slot && slot <= target_slot {
        -stride
    } else if source_slot > target_slot && slot >= target_slot && slot < source_slot {
        stride
    } else {
        0.0
    }
}

pub(crate) fn shifted_visual_slot(slot: usize, source_slot: usize, target_slot: usize) -> usize {
    if slot == source_slot {
        target_slot
    } else if source_slot < target_slot && slot > source_slot && slot <= target_slot {
        slot - 1
    } else if source_slot > target_slot && slot >= target_slot && slot < source_slot {
        slot + 1
    } else {
        slot
    }
}

pub(crate) fn auto_scroll_speed(
    cursor_axis: f32,
    vp_start: f32,
    vp_end: f32,
    content_start: f32,
    content_end: f32,
) -> f32 {
    if content_end - content_start <= vp_end - vp_start + 0.5 {
        return 0.0;
    }
    if cursor_axis < vp_start + AUTO_SCROLL_ZONE && vp_start > content_start + 0.5 {
        let ratio =
            ((vp_start + AUTO_SCROLL_ZONE - cursor_axis) / AUTO_SCROLL_ZONE).clamp(0.0, 1.0);
        return -AUTO_SCROLL_MAX_SPEED * ratio * ratio;
    }
    if cursor_axis > vp_end - AUTO_SCROLL_ZONE && vp_end < content_end - 0.5 {
        let ratio =
            ((cursor_axis - (vp_end - AUTO_SCROLL_ZONE)) / AUTO_SCROLL_ZONE).clamp(0.0, 1.0);
        return AUTO_SCROLL_MAX_SPEED * ratio * ratio;
    }
    0.0
}

fn current_offset(offsets: &HashMap<String, SpringOffset>, id: &str, now: Instant) -> f32 {
    offsets.get(id).map_or(0.0, |offset| offset.value(now))
}

fn any_animating(offsets: &HashMap<String, SpringOffset>, now: Instant) -> bool {
    offsets.values().any(|offset| offset.is_animating(now))
}

fn prune_finished_offsets(offsets: &mut HashMap<String, SpringOffset>, now: Instant) {
    offsets.retain(|_, offset| offset.target != 0.0 || offset.is_animating(now));
}

pub struct TabStrip<'a, Message> {
    axis: Axis,
    spacing: f32,
    padding: Padding,
    menu_bar: bool,
    metas: Vec<TabMeta>,
    children: Vec<Element<'a, Message>>,
    colors: Resolver<'a>,
    on_select: Box<dyn Fn(usize) -> Message + 'a>,
    on_reorder: Box<dyn Fn(usize, usize) -> Message + 'a>,
    on_drag_active: Box<dyn Fn(bool) -> Message + 'a>,
    on_auto_scroll: Box<dyn Fn(f32) -> Message + 'a>,
}

impl<'a, Message> TabStrip<'a, Message> {
    pub fn new(
        axis: Axis,
        colors: Resolver<'a>,
        on_select: impl Fn(usize) -> Message + 'a,
        on_reorder: impl Fn(usize, usize) -> Message + 'a,
        on_drag_active: impl Fn(bool) -> Message + 'a,
        on_auto_scroll: impl Fn(f32) -> Message + 'a,
    ) -> Self {
        Self {
            axis,
            spacing: 4.0,
            padding: Padding::ZERO,
            menu_bar: false,
            metas: Vec::new(),
            children: Vec::new(),
            colors,
            on_select: Box::new(on_select),
            on_reorder: Box::new(on_reorder),
            on_drag_active: Box::new(on_drag_active),
            on_auto_scroll: Box::new(on_auto_scroll),
        }
    }

    pub fn spacing(mut self, spacing: f32) -> Self {
        self.spacing = spacing;
        self
    }

    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    pub fn menu_bar(mut self, menu_bar: bool) -> Self {
        self.menu_bar = menu_bar;
        self
    }

    pub fn push(
        mut self,
        id: String,
        doc_index: usize,
        selected: bool,
        content: impl Into<Element<'a, Message>>,
    ) -> Self {
        self.metas.push(TabMeta {
            id,
            doc_index,
            selected,
        });
        self.children.push(content.into());
        self
    }

    fn strip_metrics(&self, layout: Layout<'_>) -> Option<(f32, f32, f32)> {
        let first = layout.children().next()?.bounds();
        let origin = self.axis.coord(first.position());
        let tab_len = self.axis.size_len(first.size());
        let stride = tab_len + self.spacing;
        Some((origin, tab_len, stride))
    }

    fn update_neighbor_offsets(
        &self,
        state: &mut TabStripState,
        source_slot: usize,
        target_slot: usize,
        stride: f32,
        now: Instant,
    ) {
        for (slot, meta) in self.metas.iter().enumerate() {
            if slot == source_slot {
                continue;
            }
            let target = neighbor_target_offset(slot, source_slot, target_slot, stride);
            let curr = current_offset(&state.offsets, &meta.id, now);
            if let Some(existing) = state.offsets.get(&meta.id) {
                if (existing.target - target).abs() <= 0.01 {
                    continue;
                }
            } else if target == 0.0 {
                continue;
            }
            if (target - curr).abs() > 0.5 {
                state.offsets.insert(
                    meta.id.clone(),
                    SpringOffset {
                        from: curr,
                        target,
                        start: now,
                    },
                );
            } else if target == 0.0 {
                state.offsets.remove(&meta.id);
            } else {
                state.offsets.insert(
                    meta.id.clone(),
                    SpringOffset {
                        from: target,
                        target,
                        start: now,
                    },
                );
            }
        }
    }

    fn cancel_drag_to_origin(
        &self,
        state: &mut TabStripState,
        source_slot: usize,
        drag_pos: f32,
        doc_id: String,
        origin: f32,
        stride: f32,
    ) {
        let now = Instant::now();
        let from = drag_pos - (origin + source_slot as f32 * stride);
        if from.abs() > 0.5 {
            state.offsets.insert(
                doc_id,
                SpringOffset {
                    from,
                    target: 0.0,
                    start: now,
                },
            );
        }
        for (slot, meta) in self.metas.iter().enumerate() {
            if slot == source_slot {
                continue;
            }
            let curr = current_offset(&state.offsets, &meta.id, now);
            if curr.abs() > 0.5 {
                state.offsets.insert(
                    meta.id.clone(),
                    SpringOffset {
                        from: curr,
                        target: 0.0,
                        start: now,
                    },
                );
            } else {
                state.offsets.remove(&meta.id);
            }
        }
        state.phase = DragPhase::Idle;
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for TabStrip<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<TabStripState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(TabStripState::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        match self.axis {
            Axis::Horizontal => Size::new(Length::Shrink, Length::Shrink),
            Axis::Vertical => Size::new(Length::Fill, Length::Shrink),
        }
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        match self.axis {
            Axis::Horizontal => {
                let child_limits = limits.loose();
                let count = self.children.len();
                let mut nodes = Vec::with_capacity(count);
                let mut x = self.padding.left;
                let mut max_h: f32 = 0.0;
                for (i, (child, child_tree)) in
                    self.children.iter_mut().zip(&mut tree.children).enumerate()
                {
                    let mut node =
                        child
                            .as_widget_mut()
                            .layout(child_tree, renderer, &child_limits);
                    let size = node.size();
                    node = node.move_to(Point::new(x, self.padding.top));
                    x += size.width;
                    if i + 1 < count {
                        x += self.spacing;
                    }
                    max_h = max_h.max(size.height);
                    nodes.push(node);
                }
                let total = Size::new(
                    x + self.padding.right,
                    max_h + self.padding.top + self.padding.bottom,
                );
                layout::Node::with_children(total, nodes)
            }
            Axis::Vertical => {
                let pad_x = self.padding.left + self.padding.right;
                let inner_w = (limits.max().width - pad_x).max(0.0);
                let child_limits =
                    layout::Limits::new(Size::new(inner_w, 0.0), Size::new(inner_w, f32::INFINITY));
                let count = self.children.len();
                let mut nodes = Vec::with_capacity(count);
                let mut y = self.padding.top;
                for (i, (child, child_tree)) in
                    self.children.iter_mut().zip(&mut tree.children).enumerate()
                {
                    let mut node =
                        child
                            .as_widget_mut()
                            .layout(child_tree, renderer, &child_limits);
                    let size = node.size();
                    node = node.move_to(Point::new(self.padding.left, y));
                    y += size.height;
                    if i + 1 < count {
                        y += self.spacing;
                    }
                    nodes.push(node);
                }
                let total = Size::new(limits.max().width, y + self.padding.bottom);
                layout::Node::with_children(total, nodes)
            }
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn iced::advanced::widget::Operation,
    ) {
        operation.traverse(&mut |operation| {
            for ((child, child_tree), child_layout) in self
                .children
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                child
                    .as_widget_mut()
                    .operate(child_tree, child_layout, renderer, operation);
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<TabStripState>();

        // Guard against external tab mutations (e.g., closed/opened mid-drag).
        let stale = match &state.phase {
            DragPhase::Idle => false,
            DragPhase::Pending {
                source_slot,
                doc_id,
                ..
            }
            | DragPhase::Dragging {
                source_slot,
                doc_id,
                ..
            } => {
                *source_slot >= self.metas.len()
                    || self.metas[*source_slot].id != *doc_id
                    || self.metas.len() <= 1
            }
        };
        if stale {
            let was_dragging = matches!(state.phase, DragPhase::Dragging { .. });
            state.phase = DragPhase::Idle;
            state.offsets.clear();
            if was_dragging {
                shell.publish((self.on_drag_active)(false));
            }
            shell.request_redraw();
        }

        let Some((origin, tab_len, stride)) = self.strip_metrics(layout) else {
            return;
        };
        let count = self.metas.len();
        let max_pos = origin + count.saturating_sub(1) as f32 * stride;

        if matches!(event, Event::Window(window::Event::Unfocused)) {
            match state.phase.clone() {
                DragPhase::Dragging {
                    source_slot,
                    doc_id,
                    drag_pos,
                    ..
                } => {
                    self.cancel_drag_to_origin(
                        state,
                        source_slot,
                        drag_pos,
                        doc_id,
                        origin,
                        stride,
                    );
                    shell.publish((self.on_drag_active)(false));
                    shell.request_redraw();
                }
                DragPhase::Pending { .. } => {
                    state.phase = DragPhase::Idle;
                    shell.request_redraw();
                }
                DragPhase::Idle => {}
            }
        }

        if matches!(
            event,
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(Named::Escape),
                ..
            })
        ) {
            match state.phase.clone() {
                DragPhase::Dragging {
                    source_slot,
                    doc_id,
                    drag_pos,
                    ..
                } => {
                    // Cancel visually without publishing TabDragActive(false):
                    // App::subscription emits Message::Dismiss for Escape and consumes
                    // self.tab_dragging so pressing Escape only cancels the drag.
                    self.cancel_drag_to_origin(
                        state,
                        source_slot,
                        drag_pos,
                        doc_id,
                        origin,
                        stride,
                    );
                    shell.capture_event();
                    shell.request_redraw();
                    return;
                }
                DragPhase::Pending { .. } => {
                    state.phase = DragPhase::Idle;
                    shell.request_redraw();
                }
                DragPhase::Idle => {}
            }
        }

        match &state.phase {
            DragPhase::Dragging {
                source_slot,
                target_slot,
                doc_id,
                grab_offset,
                drag_pos,
                last_frame,
            } => {
                let source_slot = *source_slot;
                let target_slot = *target_slot;
                let doc_id = doc_id.clone();
                let grab_offset = *grab_offset;
                let drag_pos = *drag_pos;
                let last_frame = *last_frame;

                match event {
                    Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                        if let Some(pos) = cursor.position() {
                            let new_drag_pos =
                                (self.axis.coord(pos) - grab_offset).clamp(origin, max_pos);
                            let new_target =
                                target_slot_for(new_drag_pos, origin, tab_len, stride, count);
                            let now = Instant::now();
                            if new_target != target_slot {
                                self.update_neighbor_offsets(
                                    state,
                                    source_slot,
                                    new_target,
                                    stride,
                                    now,
                                );
                            }
                            state.phase = DragPhase::Dragging {
                                source_slot,
                                target_slot: new_target,
                                doc_id,
                                grab_offset,
                                drag_pos: new_drag_pos,
                                last_frame,
                            };
                            shell.capture_event();
                            shell.request_redraw();
                        }
                    }
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                        let now = Instant::now();
                        if source_slot != target_slot {
                            let dragged_from = drag_pos - (origin + target_slot as f32 * stride);
                            if dragged_from.abs() > 0.5 {
                                state.offsets.insert(
                                    doc_id,
                                    SpringOffset {
                                        from: dragged_from,
                                        target: 0.0,
                                        start: now,
                                    },
                                );
                            }
                            for (slot, meta) in self.metas.iter().enumerate() {
                                if slot == source_slot {
                                    continue;
                                }
                                let curr = current_offset(&state.offsets, &meta.id, now);
                                let new_slot = shifted_visual_slot(slot, source_slot, target_slot);
                                let settle_from = (slot as f32 - new_slot as f32) * stride + curr;
                                if settle_from.abs() > 0.5 {
                                    state.offsets.insert(
                                        meta.id.clone(),
                                        SpringOffset {
                                            from: settle_from,
                                            target: 0.0,
                                            start: now,
                                        },
                                    );
                                } else {
                                    state.offsets.remove(&meta.id);
                                }
                            }
                            state.phase = DragPhase::Idle;
                            shell.publish((self.on_drag_active)(false));
                            shell.publish((self.on_reorder)(
                                self.metas[source_slot].doc_index,
                                self.metas[target_slot].doc_index,
                            ));
                        } else {
                            self.cancel_drag_to_origin(
                                state,
                                source_slot,
                                drag_pos,
                                doc_id,
                                origin,
                                stride,
                            );
                            shell.publish((self.on_drag_active)(false));
                        }
                        shell.capture_event();
                        shell.request_redraw();
                    }
                    Event::Window(window::Event::RedrawRequested(now)) => {
                        let mut cur_drag_pos = drag_pos;
                        let mut cur_target = target_slot;
                        let mut next_last_frame = None;

                        if let Some(pos) = cursor.position() {
                            cur_drag_pos =
                                (self.axis.coord(pos) - grab_offset).clamp(origin, max_pos);
                            cur_target =
                                target_slot_for(cur_drag_pos, origin, tab_len, stride, count);
                            if cur_target != target_slot {
                                self.update_neighbor_offsets(
                                    state,
                                    source_slot,
                                    cur_target,
                                    stride,
                                    *now,
                                );
                            }

                            let (vp_start, vp_end) = self.axis.rect_span(*viewport);
                            let (content_start, content_end) = self.axis.rect_span(layout.bounds());
                            let speed = auto_scroll_speed(
                                self.axis.coord(pos),
                                vp_start,
                                vp_end,
                                content_start,
                                content_end,
                            );
                            if speed != 0.0 {
                                let dt = last_frame
                                    .map_or(0.0, |prev| (*now - prev).as_secs_f32().min(0.05));
                                next_last_frame = Some(*now);
                                if dt > 0.0 {
                                    shell.publish((self.on_auto_scroll)(speed * dt));
                                }
                                shell.request_redraw();
                            }
                        }

                        state.phase = DragPhase::Dragging {
                            source_slot,
                            target_slot: cur_target,
                            doc_id,
                            grab_offset,
                            drag_pos: cur_drag_pos,
                            last_frame: next_last_frame,
                        };
                        if any_animating(&state.offsets, *now) {
                            shell.request_redraw();
                        }
                    }
                    _ => {}
                }
            }
            DragPhase::Pending {
                source_slot,
                doc_id,
                press_pos,
                grab_offset,
            } => {
                let source_slot = *source_slot;
                let doc_id = doc_id.clone();
                let press_pos = *press_pos;
                let grab_offset = *grab_offset;

                match event {
                    Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                        if let Some(pos) = cursor.position() {
                            if pos.distance(press_pos) >= DRAG_THRESHOLD {
                                let drag_pos =
                                    (self.axis.coord(pos) - grab_offset).clamp(origin, max_pos);
                                let target_slot =
                                    target_slot_for(drag_pos, origin, tab_len, stride, count);
                                let now = Instant::now();
                                self.update_neighbor_offsets(
                                    state,
                                    source_slot,
                                    target_slot,
                                    stride,
                                    now,
                                );
                                state.phase = DragPhase::Dragging {
                                    source_slot,
                                    target_slot,
                                    doc_id,
                                    grab_offset,
                                    drag_pos,
                                    last_frame: None,
                                };
                                shell.publish((self.on_drag_active)(true));
                                shell.capture_event();
                                shell.request_redraw();
                            }
                        }
                    }
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                        state.phase = DragPhase::Idle;
                        shell.capture_event();
                        shell.request_redraw();
                    }
                    _ => {
                        for ((child, child_tree), child_layout) in self
                            .children
                            .iter_mut()
                            .zip(&mut tree.children)
                            .zip(layout.children())
                        {
                            child.as_widget_mut().update(
                                child_tree,
                                event,
                                child_layout,
                                cursor,
                                renderer,
                                clipboard,
                                shell,
                                viewport,
                            );
                        }
                        if let Event::Window(window::Event::RedrawRequested(now)) = event {
                            prune_finished_offsets(&mut state.offsets, *now);
                            if any_animating(&state.offsets, *now) {
                                shell.request_redraw();
                            }
                        }
                    }
                }
            }
            DragPhase::Idle => {
                for ((child, child_tree), child_layout) in self
                    .children
                    .iter_mut()
                    .zip(&mut tree.children)
                    .zip(layout.children())
                {
                    child.as_widget_mut().update(
                        child_tree,
                        event,
                        child_layout,
                        cursor,
                        renderer,
                        clipboard,
                        shell,
                        viewport,
                    );
                }

                let hovered = layout
                    .children()
                    .position(|child_layout| cursor.is_over(child_layout.bounds()));
                if hovered != state.hovered_slot {
                    state.hovered_slot = hovered;
                    shell.request_redraw();
                }

                if !shell.is_event_captured() {
                    if let Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) = event {
                        if let Some(slot) = hovered {
                            if let Some(pos) = cursor.position() {
                                shell.publish((self.on_select)(self.metas[slot].doc_index));
                                if count > 1 {
                                    let slot_start = origin + slot as f32 * stride;
                                    state.phase = DragPhase::Pending {
                                        source_slot: slot,
                                        doc_id: self.metas[slot].id.clone(),
                                        press_pos: pos,
                                        grab_offset: self.axis.coord(pos) - slot_start,
                                    };
                                }
                                shell.capture_event();
                                shell.request_redraw();
                            }
                        }
                    }
                }

                if let Event::Window(window::Event::RedrawRequested(now)) = event {
                    prune_finished_offsets(&mut state.offsets, *now);
                    if any_animating(&state.offsets, *now) {
                        shell.request_redraw();
                    }
                }
            }
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;

        let state = tree.state.downcast_ref::<TabStripState>();
        let now = Instant::now();
        let colors = self.colors.get(theme);

        let dragging_slot = match &state.phase {
            DragPhase::Dragging {
                source_slot,
                drag_pos,
                ..
            } => Some((*source_slot, *drag_pos)),
            _ => None,
        };
        let is_dragging = dragging_slot.is_some();
        let pending_slot = match &state.phase {
            DragPhase::Pending { source_slot, .. } => Some(*source_slot),
            _ => None,
        };

        for (slot, ((meta, child), (child_tree, child_layout))) in self
            .metas
            .iter()
            .zip(&self.children)
            .zip(tree.children.iter().zip(layout.children()))
            .enumerate()
        {
            if dragging_slot.is_some_and(|(src, _)| src == slot) {
                continue;
            }
            let bounds = child_layout.bounds();
            let off = current_offset(&state.offsets, &meta.id, now);
            let translation = self.axis.vector(off);
            let status = if is_dragging {
                button::Status::Active
            } else if pending_slot == Some(slot) {
                button::Status::Pressed
            } else if cursor.is_over(bounds) {
                button::Status::Hovered
            } else {
                button::Status::Active
            };
            let btn_style = match self.axis {
                Axis::Horizontal => colors.top_tab_style(status, meta.selected, self.menu_bar),
                Axis::Vertical => colors.flat(status, meta.selected),
            };
            let child_cursor = if is_dragging {
                mouse::Cursor::Unavailable
            } else {
                cursor
            };
            let child_viewport = Rectangle {
                x: viewport.x - translation.x,
                y: viewport.y - translation.y,
                ..*viewport
            };

            renderer.with_translation(translation, |renderer| {
                if btn_style.background.is_some()
                    || btn_style.border.width > 0.0
                    || btn_style.shadow.color.a > 0.0
                {
                    renderer.fill_quad(
                        Quad {
                            bounds,
                            border: btn_style.border,
                            shadow: btn_style.shadow,
                            snap: btn_style.snap,
                        },
                        btn_style
                            .background
                            .unwrap_or(iced::Background::Color(Color::TRANSPARENT)),
                    );
                }
                child.as_widget().draw(
                    child_tree,
                    renderer,
                    theme,
                    &renderer::Style {
                        text_color: btn_style.text_color,
                    },
                    child_layout,
                    child_cursor,
                    &child_viewport,
                );
            });

            if self.axis == Axis::Horizontal && slot + 1 < self.metas.len() {
                let next_selected = self.metas[slot + 1].selected;
                let next_hovered = state.hovered_slot == Some(slot + 1);
                let active_pair = meta.selected
                    || next_selected
                    || status == button::Status::Hovered
                    || next_hovered
                    || dragging_slot.is_some_and(|(src, _)| src == slot || src == slot + 1);
                if !active_pair && off.abs() < 0.5 {
                    let div_x = bounds.x + bounds.width + (self.spacing - 1.0) * 0.5;
                    let div_h = 18.0f32.min(bounds.height);
                    renderer.fill_quad(
                        Quad {
                            bounds: Rectangle {
                                x: div_x,
                                y: bounds.y + (bounds.height - div_h) * 0.5,
                                width: 1.0,
                                height: div_h,
                            },
                            border: iced::Border::default(),
                            shadow: Shadow::default(),
                            snap: true,
                        },
                        colors.border.scale_alpha(0.75),
                    );
                }
            }
        }

        if let Some((source_slot, drag_pos)) = dragging_slot {
            if let (Some(child), Some(child_tree), Some(child_layout)) = (
                self.children.get(source_slot),
                tree.children.get(source_slot),
                layout.children().nth(source_slot),
            ) {
                let bounds = child_layout.bounds();
                let base_origin = self.axis.coord(bounds.position());
                let translation = self.axis.vector(drag_pos - base_origin);
                let mut btn_style = match self.axis {
                    Axis::Horizontal => {
                        colors.top_tab_style(button::Status::Pressed, true, self.menu_bar)
                    }
                    Axis::Vertical => colors.flat(button::Status::Pressed, true),
                };
                btn_style.border.color = colors.border.scale_alpha(0.6);
                btn_style.border.width = 1.0;
                btn_style.shadow = Shadow {
                    color: Color::BLACK.scale_alpha(0.24),
                    offset: Vector::new(0.0, 2.0),
                    blur_radius: 8.0,
                };
                let child_viewport = Rectangle {
                    x: viewport.x - translation.x,
                    y: viewport.y - translation.y,
                    ..*viewport
                };

                renderer.with_layer(*viewport, |renderer| {
                    renderer.with_translation(translation, |renderer| {
                        renderer.fill_quad(
                            Quad {
                                bounds,
                                border: btn_style.border,
                                shadow: btn_style.shadow,
                                snap: btn_style.snap,
                            },
                            btn_style
                                .background
                                .unwrap_or(iced::Background::Color(Color::TRANSPARENT)),
                        );
                        child.as_widget().draw(
                            child_tree,
                            renderer,
                            theme,
                            &renderer::Style {
                                text_color: btn_style.text_color,
                            },
                            child_layout,
                            mouse::Cursor::Unavailable,
                            &child_viewport,
                        );
                    });
                });
            }
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        let state = tree.state.downcast_ref::<TabStripState>();
        if matches!(state.phase, DragPhase::Dragging { .. }) {
            return None;
        }
        overlay::from_children(
            &mut self.children,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<TabStripState>();
        if matches!(state.phase, DragPhase::Dragging { .. }) {
            return mouse::Interaction::Grabbing;
        }
        for ((child, child_tree), child_layout) in self
            .children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
        {
            let interaction = child.as_widget().mouse_interaction(
                child_tree,
                child_layout,
                cursor,
                viewport,
                renderer,
            );
            if interaction != mouse::Interaction::None {
                return interaction;
            }
        }
        if layout
            .children()
            .any(|child_layout| cursor.is_over(child_layout.bounds()))
        {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }
}

impl<'a, Message: 'a> From<TabStrip<'a, Message>> for Element<'a, Message, Theme, iced::Renderer> {
    fn from(strip: TabStrip<'a, Message>) -> Self {
        Element::new(strip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_out_cubic_bounds_and_monotonicity() {
        assert_eq!(ease_out_cubic(-0.5), 0.0);
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        assert_eq!(ease_out_cubic(1.5), 1.0);
        let a = ease_out_cubic(0.25);
        let b = ease_out_cubic(0.5);
        let c = ease_out_cubic(0.75);
        assert!(0.0 < a && a < b && b < c && c < 1.0);
    }

    #[test]
    fn target_slot_for_tracks_midpoint_crossing_and_clamps() {
        let origin = 10.0;
        let tab_len = 216.0;
        let stride = 220.0;
        assert_eq!(target_slot_for(0.0, origin, tab_len, stride, 4), 0);
        assert_eq!(target_slot_for(110.0, origin, tab_len, stride, 4), 0);
        // Crossing midpoint of slot 1 (10 + 220 = 230, so drag_pos + 108 >= 230 -> drag_pos >= 122)
        assert_eq!(target_slot_for(121.0, origin, tab_len, stride, 4), 0);
        assert_eq!(target_slot_for(123.0, origin, tab_len, stride, 4), 1);
        assert_eq!(target_slot_for(343.0, origin, tab_len, stride, 4), 2);
        assert_eq!(target_slot_for(5000.0, origin, tab_len, stride, 4), 3);
        assert_eq!(target_slot_for(50.0, origin, tab_len, stride, 1), 0);
    }

    #[test]
    fn neighbor_offsets_and_shifted_slots_align_across_directions() {
        let stride = 220.0;
        // Drag slot 0 forward to slot 2: slots 1 and 2 shift left by 1 stride.
        assert_eq!(neighbor_target_offset(0, 0, 2, stride), 0.0);
        assert_eq!(neighbor_target_offset(1, 0, 2, stride), -stride);
        assert_eq!(neighbor_target_offset(2, 0, 2, stride), -stride);
        assert_eq!(neighbor_target_offset(3, 0, 2, stride), 0.0);
        assert_eq!(shifted_visual_slot(0, 0, 2), 2);
        assert_eq!(shifted_visual_slot(1, 0, 2), 0);
        assert_eq!(shifted_visual_slot(2, 0, 2), 1);
        assert_eq!(shifted_visual_slot(3, 0, 2), 3);

        // Drag slot 3 backward to slot 1: slots 1 and 2 shift right by 1 stride.
        assert_eq!(neighbor_target_offset(0, 3, 1, stride), 0.0);
        assert_eq!(neighbor_target_offset(1, 3, 1, stride), stride);
        assert_eq!(neighbor_target_offset(2, 3, 1, stride), stride);
        assert_eq!(neighbor_target_offset(3, 3, 1, stride), 0.0);
        assert_eq!(shifted_visual_slot(0, 3, 1), 0);
        assert_eq!(shifted_visual_slot(1, 3, 1), 2);
        assert_eq!(shifted_visual_slot(2, 3, 1), 3);
        assert_eq!(shifted_visual_slot(3, 3, 1), 1);
    }

    #[test]
    fn auto_scroll_speed_respects_overflow_bounds_and_edges() {
        // No overflow: always 0.
        assert_eq!(auto_scroll_speed(5.0, 0.0, 500.0, 0.0, 400.0), 0.0);
        assert_eq!(auto_scroll_speed(495.0, 0.0, 500.0, 0.0, 500.0), 0.0);

        // Overflowing, viewport in middle: [200, 700] inside [0, 1200].
        assert_eq!(auto_scroll_speed(450.0, 200.0, 700.0, 0.0, 1200.0), 0.0);
        let left_slow = auto_scroll_speed(220.0, 200.0, 700.0, 0.0, 1200.0);
        let left_fast = auto_scroll_speed(190.0, 200.0, 700.0, 0.0, 1200.0);
        assert!(left_slow < 0.0);
        assert_eq!(left_fast, -AUTO_SCROLL_MAX_SPEED);
        assert!(left_fast < left_slow);

        let right_slow = auto_scroll_speed(680.0, 200.0, 700.0, 0.0, 1200.0);
        let right_fast = auto_scroll_speed(710.0, 200.0, 700.0, 0.0, 1200.0);
        assert!(right_slow > 0.0);
        assert_eq!(right_fast, AUTO_SCROLL_MAX_SPEED);
        assert!(right_fast > right_slow);

        // Clamped at content ends.
        assert_eq!(auto_scroll_speed(5.0, 0.0, 500.0, 0.0, 1200.0), 0.0);
        assert_eq!(auto_scroll_speed(1195.0, 700.0, 1200.0, 0.0, 1200.0), 0.0);
    }
}
