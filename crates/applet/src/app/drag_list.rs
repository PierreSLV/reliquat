// SPDX-License-Identifier: GPL-3.0-or-later

//! A vertical list whose rows are reordered by dragging their left handle.
//!
//! libcosmic only provides a horizontal reorderable row, which also uses the
//! horizontal position to choose the slot. Here only the vertical position
//! counts and a drag can only start on the handle, so the buttons of a row
//! keep working.

use cosmic::{
    Renderer, Theme,
    iced::advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget,
        layout::{Limits, Node},
        mouse, overlay, renderer,
        widget::{
            Operation, Tree,
            tree::{self, Tag},
        },
    },
    iced::{
        Background, Border, Color, Element, Event, Length, Point, Rectangle, Size, Vector, touch,
        window,
    },
};

fn finger(event: &Event) -> Option<touch::Finger> {
    match event {
        Event::Touch(
            touch::Event::FingerPressed { id, .. }
            | touch::Event::FingerMoved { id, .. }
            | touch::Event::FingerLifted { id, .. }
            | touch::Event::FingerLost { id, .. },
        ) => Some(*id),
        _ => None,
    }
}

/// Distance before a press on the handle becomes a drag.
const THRESHOLD: f32 = 4.;

pub(super) struct DragList<'a, Key, Message> {
    keys: Vec<Key>,
    rows: Vec<Element<'a, Message, Theme, Renderer>>,
    spacing: f32,
    /// Size of the handle, from the top left corner of a row.
    handle: Size,
    on_reorder: Box<dyn Fn(Vec<Key>) -> Message + 'a>,
}

#[derive(Clone, Copy)]
struct Grip<Key> {
    key: Key,
    /// Pointer position when pressed, relative to the list.
    start: f32,
    /// Current pointer position, relative to the list.
    now: f32,
    dragging: bool,
    /// `None` for the mouse.
    finger: Option<touch::Finger>,
}

struct State<Key> {
    keys: Vec<Key>,
    grip: Option<Grip<Key>>,
}

impl<'a, Key: Copy + PartialEq + 'static, Message> DragList<'a, Key, Message> {
    pub fn new(spacing: f32, handle: Size, on_reorder: impl Fn(Vec<Key>) -> Message + 'a) -> Self {
        Self {
            keys: vec![],
            rows: vec![],
            spacing,
            handle,
            on_reorder: Box::new(on_reorder),
        }
    }

    pub fn push(mut self, key: Key, row: impl Into<Element<'a, Message, Theme, Renderer>>) -> Self {
        self.keys.push(key);
        self.rows.push(row.into());
        self
    }

    fn handle_at(&self, layout: Layout<'_>, position: Point) -> Option<usize> {
        layout
            .children()
            .position(|row| Rectangle::new(row.bounds().position(), self.handle).contains(position))
    }

    /// Row being dragged, its vertical offset and the slot it would take.
    fn drag(&self, state: &State<Key>, layout: Layout<'_>) -> Option<(usize, f32, usize)> {
        let grip = state.grip.filter(|grip| grip.dragging)?;
        let from = self.keys.iter().position(|key| *key == grip.key)?;
        let top = layout.bounds().y;
        let rows: Vec<Rectangle> = layout.children().map(|row| row.bounds()).collect();
        let row = rows.get(from)?;
        // The row stays inside the list, wherever the pointer goes.
        let offset = (grip.now - grip.start).clamp(
            top - row.y,
            (top + layout.bounds().height - row.y - row.height).max(top - row.y),
        );
        let (start, end) = (row.y + offset, row.y + row.height + offset);
        // Leading edge past the middle of a neighbor: rows may differ in height.
        let above = rows[..from].iter().filter(|r| start < r.center_y()).count();
        let below = rows[from + 1..]
            .iter()
            .filter(|r| end > r.center_y())
            .count();
        Some((from, offset, from + below - above))
    }

    /// Vertical shift of a row at rest while another one is dragged.
    fn shift(&self, index: usize, from: usize, to: usize, height: f32) -> f32 {
        if from < index && index <= to {
            -(height + self.spacing)
        } else if to <= index && index < from {
            height + self.spacing
        } else {
            0.
        }
    }
}

impl<Key: Copy + PartialEq + 'static, Message> Widget<Message, Theme, Renderer>
    for DragList<'_, Key, Message>
{
    fn tag(&self) -> Tag {
        Tag::of::<State<Key>>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::<Key> {
            keys: self.keys.clone(),
            grip: None,
        })
    }

    fn children(&self) -> Vec<Tree> {
        self.rows.iter().map(Tree::new).collect()
    }

    fn diff(&mut self, tree: &mut Tree) {
        // Follow the keys: a moved row keeps its focus and button states.
        let state = tree.state.downcast_mut::<State<Key>>();
        let mut previous: Vec<_> = state
            .keys
            .drain(..)
            .zip(std::mem::take(&mut tree.children))
            .collect();
        state.keys.clone_from(&self.keys);
        if state
            .grip
            .is_some_and(|grip| !self.keys.contains(&grip.key))
        {
            state.grip = None;
        }
        for (key, row) in self.keys.iter().zip(&mut self.rows) {
            let mut child = previous
                .iter()
                .position(|(old, _)| old == key)
                .map_or_else(|| Tree::new(&*row), |i| previous.swap_remove(i).1);
            row.as_widget_mut().diff(&mut child);
            tree.children.push(child);
        }
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &Limits) -> Node {
        let limits = limits.width(Length::Fill).loose();
        let mut y = 0.;
        let mut nodes = Vec::with_capacity(self.rows.len());
        for (row, tree) in self.rows.iter_mut().zip(&mut tree.children) {
            if !nodes.is_empty() {
                y += self.spacing;
            }
            let node = row
                .as_widget_mut()
                .layout(tree, renderer, &limits)
                .move_to(Point::new(0., y));
            y += node.size().height;
            nodes.push(node);
        }
        Node::with_children(Size::new(limits.max().width, y), nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            for ((row, tree), layout) in self
                .rows
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                row.as_widget_mut()
                    .operate(tree, layout, renderer, operation);
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let top = layout.bounds().y;
        let state = tree.state.downcast_mut::<State<Key>>();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. })
                if state
                    .grip
                    .is_none_or(|grip| !grip.dragging || grip.finger == finger(event)) =>
            {
                state.grip = cursor
                    .position_over(*viewport)
                    .and_then(|at| Some((self.handle_at(layout, at)?, at.y - top)))
                    .map(|(index, y)| Grip {
                        key: self.keys[index],
                        start: y,
                        now: y,
                        dragging: false,
                        finger: finger(event),
                    });
            }
            Event::Mouse(mouse::Event::CursorMoved { .. })
            | Event::Touch(touch::Event::FingerMoved { .. }) => {
                if let Some(grip) = &mut state.grip
                    && grip.finger == finger(event)
                {
                    // Outside its bounds, the scrollable around the list lifts
                    // the cursor but keeps its position in scrolled coordinates.
                    if let Some(position) = cursor.land().position() {
                        grip.now = position.y - top;
                    }
                    if grip.finger.is_some() {
                        // Or the page would take the finger to scroll.
                        shell.capture_event();
                    }
                    if !grip.dragging && (grip.now - grip.start).abs() >= THRESHOLD {
                        grip.dragging = true;
                        // The press no longer belongs to the button below.
                        let release =
                            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
                        if let Some(index) = self.keys.iter().position(|key| *key == grip.key)
                            && let Some(row_layout) = layout.children().nth(index)
                        {
                            self.rows[index].as_widget_mut().update(
                                &mut tree.children[index],
                                &release,
                                row_layout,
                                mouse::Cursor::Unavailable,
                                renderer,
                                clipboard,
                                shell,
                                viewport,
                            );
                        }
                    }
                    if grip.dragging {
                        shell.capture_event();
                        shell.request_redraw();
                        return;
                    }
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerLifted { .. })
                if state.grip.is_some_and(|grip| grip.finger == finger(event)) =>
            {
                let drag = self.drag(state, layout);
                if state.grip.take().is_some_and(|grip| grip.dragging) {
                    if let Some((from, _, to)) = drag
                        && from != to
                    {
                        let mut keys = self.keys.clone();
                        let key = keys.remove(from);
                        keys.insert(to, key);
                        shell.publish((self.on_reorder)(keys));
                    }
                    shell.capture_event();
                    shell.request_redraw();
                    return;
                }
            }
            Event::Touch(touch::Event::FingerLost { .. })
            | Event::Window(window::Event::Unfocused)
                if state.grip.is_some_and(|grip| {
                    matches!(event, Event::Window(_)) || grip.finger == finger(event)
                }) =>
            {
                state.grip = None;
                shell.request_redraw();
            }
            _ => {}
        }
        for ((row, tree), layout) in self
            .rows
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            row.as_widget_mut().update(
                tree, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        if let Some(grip) = tree.state.downcast_ref::<State<Key>>().grip
            && grip.dragging
        {
            return mouse::Interaction::Grabbing;
        }
        if cursor
            .position_over(*viewport)
            .is_some_and(|at| self.handle_at(layout, at).is_some())
        {
            return mouse::Interaction::Grab;
        }
        self.rows
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((row, tree), layout)| {
                row.as_widget()
                    .mouse_interaction(tree, layout, cursor, viewport, renderer)
            })
            .max()
            .unwrap_or_default()
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let drag = self.drag(tree.state.downcast_ref::<State<Key>>(), layout);
        // No hover feedback under the row being moved.
        let cursor = if drag.is_some() {
            mouse::Cursor::Unavailable
        } else {
            cursor
        };
        let height = drag
            .and_then(|(from, ..)| layout.children().nth(from))
            .map_or(0., |row| row.bounds().height);
        let mut dragged = None;
        for (index, ((row, tree), layout)) in self
            .rows
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .enumerate()
        {
            let mut shift = 0.;
            if let Some((from, offset, to)) = drag {
                if index == from {
                    dragged = Some((row, tree, layout, offset));
                    continue;
                }
                shift = self.shift(index, from, to, height);
            }
            renderer.with_translation(Vector::new(0., shift), |renderer| {
                row.as_widget()
                    .draw(tree, renderer, theme, style, layout, cursor, viewport);
            });
        }
        if let Some((row, tree, layout, offset)) = dragged {
            let palette = theme.cosmic();
            let component = &palette.background(theme.transparent).component;
            renderer.with_layer(*viewport, |renderer| {
                renderer.with_translation(Vector::new(0., offset), |renderer| {
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: layout.bounds().expand([0., super::CLICKABLE_ROW_INSET]),
                            border: Border {
                                color: Color::from(palette.accent.base),
                                width: 1.,
                                radius: palette.corner_radii.radius_s.into(),
                            },
                            ..Default::default()
                        },
                        Background::Color(component.base.into()),
                    );
                    row.as_widget()
                        .draw(tree, renderer, theme, style, layout, cursor, viewport);
                });
            });
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        overlay::from_children(
            &mut self.rows,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Key: Copy + PartialEq + 'static, Message: 'a> From<DragList<'a, Key, Message>>
    for Element<'a, Message, Theme, Renderer>
where
    Key: 'a,
{
    fn from(list: DragList<'a, Key, Message>) -> Self {
        Element::new(list)
    }
}
