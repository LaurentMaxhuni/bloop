//! A focus ring that fades in and out instead of snapping.
//!
//! The wrapped input keeps its resting border whatever its focus ([`crate::style::input_calm`]);
//! [`ring`] asks the input whether it is focused (through the same `Focusable` operation
//! iced's focus commands use) and draws the ring colour over that border with an eased
//! opacity. It asks for redraws only while the ring fades.

use iced::{
    Border, Color, Element, Event, Length, Rectangle, Size, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Id, Operation, Tree, operation::Focusable, tree},
    },
    widget::text_input::TextInput,
    window,
};
use std::time::Instant;

/// How quickly the ring follows focus, per second.
const RATE: f32 = 18.0;

/// `content` with a ring of `color` that fades in while it has focus.
pub fn ring<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    color: Color,
    radius: f32,
    animate: bool,
) -> Element<'a, Message> {
    Element::new(Ring {
        content: content.into(),
        color,
        radius,
        animate,
    })
}

/// A text input that gets a fading ring once it becomes an element; keeps the input's
/// own builder calls (`id`, `on_submit`, `width`) chaining.
pub struct RingInput<'a, Message> {
    input: TextInput<'a, Message>,
    color: Color,
    radius: f32,
    animate: bool,
}

impl<'a, Message: Clone + 'a> RingInput<'a, Message> {
    pub fn new(input: TextInput<'a, Message>, color: Color, radius: f32, animate: bool) -> Self {
        Self {
            input,
            color,
            radius,
            animate,
        }
    }

    pub fn id(mut self, id: impl Into<iced::widget::Id>) -> Self {
        self.input = self.input.id(id);
        self
    }

    pub fn on_submit(mut self, message: Message) -> Self {
        self.input = self.input.on_submit(message);
        self
    }

    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.input = self.input.width(width);
        self
    }

    pub fn secure(mut self, secure: bool) -> Self {
        self.input = self.input.secure(secure);
        self
    }
}

impl<'a, Message: Clone + 'a> From<RingInput<'a, Message>> for Element<'a, Message> {
    fn from(input: RingInput<'a, Message>) -> Self {
        ring(input.input, input.color, input.radius, input.animate)
    }
}

struct Ring<'a, Message> {
    content: Element<'a, Message>,
    color: Color,
    radius: f32,
    animate: bool,
}

#[derive(Debug, Default)]
struct State {
    shown: f32,
    focused: bool,
    last: Option<Instant>,
}

impl State {
    fn goal(&self) -> f32 {
        if self.focused { 1.0 } else { 0.0 }
    }

    fn settled(&self) -> bool {
        self.shown == self.goal()
    }

    fn advance(&mut self, dt: f32) {
        let goal = self.goal();
        let next = goal + (self.shown - goal) * (-RATE * dt).exp();
        self.shown = if (next - goal).abs() < 0.01 {
            goal
        } else {
            next
        };
    }
}

/// Reports whether any focusable widget it visits has focus.
#[derive(Default)]
struct Probe {
    focused: bool,
}

impl Operation for Probe {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn focusable(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
        self.focused |= state.is_focused();
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Ring<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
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
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        let mut probe = Probe::default();
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, &mut probe);
        let state = tree.state.downcast_mut::<State>();
        state.focused = probe.focused;
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            let dt = state.last.map_or(1.0 / 60.0, |last| {
                now.saturating_duration_since(last).as_secs_f32()
            });
            if self.animate {
                state.advance(dt.min(1.0 / 20.0));
            } else {
                state.shown = state.goal();
            }
            state.last = (!state.settled()).then_some(*now);
        }
        if !state.settled() {
            if state.last.is_none() {
                state.last = Some(Instant::now());
            }
            shell.request_redraw();
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
        let shown = tree.state.downcast_ref::<State>().shown;
        if shown > 0.001 {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: layout.bounds(),
                    border: Border {
                        color: Color {
                            a: self.color.a * shown,
                            ..self.color
                        },
                        width: 1.0,
                        radius: self.radius.into(),
                    },
                    ..renderer::Quad::default()
                },
                Color::TRANSPARENT,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_fades_in_on_focus_and_out_on_blur() {
        let mut state = State {
            focused: true,
            ..State::default()
        };
        state.advance(1.0 / 60.0);
        assert!(state.shown > 0.0 && state.shown < 1.0, "fades, not snaps");
        for _ in 0..60 {
            state.advance(1.0 / 60.0);
        }
        assert!(state.settled());
        assert_eq!(state.shown, 1.0);
        state.focused = false;
        for _ in 0..60 {
            state.advance(1.0 / 60.0);
        }
        assert!(state.settled(), "nothing ticks once it has faded");
        assert_eq!(state.shown, 0.0);
    }

    #[test]
    fn the_probe_sees_focus() {
        struct Fake(bool);
        impl Focusable for Fake {
            fn is_focused(&self) -> bool {
                self.0
            }
            fn focus(&mut self) {}
            fn unfocus(&mut self) {}
        }
        let mut probe = Probe::default();
        probe.focusable(None, Rectangle::default(), &mut Fake(false));
        assert!(!probe.focused);
        probe.focusable(None, Rectangle::default(), &mut Fake(true));
        assert!(probe.focused);
    }
}
