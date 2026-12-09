//! Hover and press micro-animations for the notch's buttons.
//!
//! Iced switches a button's style the instant the pointer arrives. [`Glow`] wraps a button
//! and fades a soft highlight in and out over it instead, then on a press dips the
//! highlight and shrinks the button a few percent, springing back on release.
//! Each glow keeps its own state in the widget tree and asks for redraws only while it
//! moves. When the pointer is elsewhere and the glow has faded, nothing ticks.

use iced::{
    Border, Color, Element, Event, Length, Rectangle, Size, Transformation, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Operation, Tree, tree},
    },
    window,
};
use std::time::Instant;

/// How quickly the hover highlight follows the pointer, per second.
const HOVER_RATE: f32 = 16.0;
/// How quickly the press dip follows the button, per second: faster in than out.
const PRESS_IN_RATE: f32 = 40.0;
const PRESS_OUT_RATE: f32 = 14.0;
/// Highlight opacity at full hover and the extra on a press.
const HOVER_ALPHA: f32 = 0.08;
const PRESS_ALPHA: f32 = 0.06;
/// How much a pressed button shrinks.
const PRESS_SHRINK: f32 = 0.04;

/// Wraps `content` (normally a button) with an animated hover highlight of `radius`,
/// drawn in `tint` (black on the light theme, white on the dark one, blended between).
pub fn glow<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    radius: f32,
    tint: Color,
    animate: bool,
) -> Element<'a, Message> {
    Element::new(Glow {
        content: content.into(),
        radius,
        tint,
        animate,
    })
}

struct Glow<'a, Message> {
    content: Element<'a, Message>,
    radius: f32,
    tint: Color,
    animate: bool,
}

#[derive(Debug, Default)]
struct State {
    hover: f32,
    press: f32,
    hovered: bool,
    pressed: bool,
    last: Option<Instant>,
}

impl State {
    fn settled(&self) -> bool {
        let goal = |on: bool| if on { 1.0 } else { 0.0 };
        self.hover == goal(self.hovered) && self.press == goal(self.pressed)
    }

    /// Moves both values toward their goals over `dt` seconds, snapping when close.
    fn advance(&mut self, dt: f32) {
        let approach = |value: f32, goal: f32, rate: f32| {
            let next = goal + (value - goal) * (-rate * dt).exp();
            if (next - goal).abs() < 0.01 {
                goal
            } else {
                next
            }
        };
        let hover_goal = if self.hovered { 1.0 } else { 0.0 };
        self.hover = approach(self.hover, hover_goal, HOVER_RATE);
        let (press_goal, rate) = if self.pressed {
            (1.0, PRESS_IN_RATE)
        } else {
            (0.0, PRESS_OUT_RATE)
        };
        self.press = approach(self.press, press_goal, rate);
    }

    fn snap(&mut self) {
        self.hover = if self.hovered { 1.0 } else { 0.0 };
        self.press = if self.pressed { 1.0 } else { 0.0 };
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Glow<'_, Message> {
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
        let child = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        layout::Node::with_children(child.size(), vec![child])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            child(layout),
            renderer,
            operation,
        );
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
        let over = cursor.is_over(layout.bounds());
        {
            let state = tree.state.downcast_mut::<State>();
            match event {
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) if over => {
                    state.pressed = true;
                }
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    state.pressed = false;
                }
                Event::Mouse(mouse::Event::CursorLeft) => {
                    state.pressed = false;
                }
                _ => {}
            }
            state.hovered = over && !matches!(event, Event::Mouse(mouse::Event::CursorLeft));
            if let Event::Window(window::Event::RedrawRequested(now)) = event {
                let dt = state
                    .last
                    .map_or(1.0 / 60.0, |last| {
                        now.saturating_duration_since(last).as_secs_f32()
                    })
                    .min(1.0 / 20.0);
                if self.animate {
                    state.advance(dt);
                } else {
                    state.snap();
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
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            child(layout),
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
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
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();
        let scale = 1.0 - PRESS_SHRINK * state.press;
        let centre = Vector::new(bounds.center_x(), bounds.center_y());
        let transform = Transformation::translate(centre.x, centre.y)
            * Transformation::scale(scale)
            * Transformation::translate(-centre.x, -centre.y);
        renderer.with_transformation(transform, |renderer| {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                child(layout),
                cursor,
                viewport,
            );
            let alpha = HOVER_ALPHA * state.hover + PRESS_ALPHA * state.press;
            if alpha > 0.001 {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds,
                        border: Border {
                            radius: self.radius.into(),
                            ..Border::default()
                        },
                        ..renderer::Quad::default()
                    },
                    Color {
                        a: alpha,
                        ..self.tint
                    },
                );
            }
        });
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
            child(layout),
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
            child(layout),
            renderer,
            viewport,
            translation,
        )
    }
}

fn child(layout: Layout<'_>) -> Layout<'_> {
    layout.children().next().unwrap_or(layout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_fades_in_and_out_and_settles() {
        let mut state = State {
            hovered: true,
            ..State::default()
        };
        state.advance(1.0 / 60.0);
        assert!(state.hover > 0.0 && state.hover < 1.0, "fades, not jumps");
        for _ in 0..60 {
            state.advance(1.0 / 60.0);
        }
        assert!(state.settled());
        assert_eq!(state.hover, 1.0);
        state.hovered = false;
        for _ in 0..60 {
            state.advance(1.0 / 60.0);
        }
        assert!(state.settled());
        assert_eq!(state.hover, 0.0);
    }

    #[test]
    fn press_dips_quickly_and_recovers_slower() {
        let mut state = State {
            pressed: true,
            ..State::default()
        };
        state.advance(1.0 / 60.0);
        let down = state.press;
        state.pressed = false;
        state.press = 1.0;
        state.advance(1.0 / 60.0);
        let up = 1.0 - state.press;
        assert!(down > up, "in {down} vs out {up}");
    }

    #[test]
    fn snap_jumps_to_the_goal() {
        let mut state = State {
            hovered: true,
            pressed: true,
            ..State::default()
        };
        state.snap();
        assert!(state.settled());
    }
}
