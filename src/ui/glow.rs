//! Hover and press micro-animations for the notch's buttons.
//!
//! Iced switches a button's style the instant the pointer arrives. [`Glow`] wraps a button
//! and fades a soft highlight in and out over it instead, then on a press dips the
//! highlight and shrinks the button a few percent, springing back on release.
//! Each glow keeps its own state in the widget tree and asks for redraws only while it
//! moves. When the pointer is elsewhere and the glow has faded, nothing ticks.

use crate::style::{Tokens, Variant};
use iced::{
    Border, Color, Element, Event, Length, Rectangle, Size, Transformation, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Operation, Tree, tree},
    },
    widget::Button,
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

/// The colour a glow fades in over its button, and how strongly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tint {
    pub color: Color,
    /// Multiplies the highlight's opacity: 1 for chrome, more for filled buttons, 0 for
    /// press-only feedback (the mascot, swatches).
    pub strength: f32,
}

impl Tint {
    /// A press dip and shrink with no highlight.
    pub const NONE: Tint = Tint {
        color: Color::TRANSPARENT,
        strength: 0.0,
    };

    /// The plain highlight: dark over a light surface, light over a dark one.
    pub fn over(light: bool) -> Self {
        Tint {
            color: if light { Color::BLACK } else { Color::WHITE },
            strength: 1.0,
        }
    }
}

/// How much stronger the highlight is over a filled button, matching the 12 % mix the
/// instant hover used.
const FILLED_STRENGTH: f32 = 1.5;

impl Tint {
    /// The tint for a button of `variant`: filled buttons (Primary, Destructive) fade
    /// toward the page background, which darkens a white button on dark and lightens a
    /// black or accent one on light; the others fade toward the text colour.
    pub fn for_variant(t: Tokens, variant: Variant) -> Self {
        match variant {
            Variant::Primary | Variant::Destructive => Tint {
                color: t.background,
                strength: FILLED_STRENGTH,
            },
            Variant::Bare => Tint::NONE,
            Variant::Secondary | Variant::Outline | Variant::Ghost => Tint {
                color: Color {
                    a: 1.0,
                    ..t.foreground
                },
                strength: 1.0,
            },
        }
    }
}

/// Wraps `content` (normally a button) with an animated hover highlight of `radius`.
pub fn glow<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    radius: f32,
    tint: Tint,
    animate: bool,
) -> Element<'a, Message> {
    Element::new(Glow {
        content: content.into(),
        radius,
        tint,
        animate,
    })
}

/// A button that glows once it becomes an element. Keeps `on_press` chaining, so call
/// sites read as they did with a plain button.
pub struct Pressable<'a, Message> {
    button: Button<'a, Message>,
    radius: f32,
    tint: Tint,
    animate: bool,
}

impl<'a, Message: Clone + 'a> Pressable<'a, Message> {
    pub fn new(button: Button<'a, Message>, radius: f32, tint: Tint, animate: bool) -> Self {
        Self {
            button,
            radius,
            tint,
            animate,
        }
    }

    pub fn on_press(mut self, message: Message) -> Self {
        self.button = self.button.on_press(message);
        self
    }

    pub fn on_press_maybe(mut self, message: Option<Message>) -> Self {
        self.button = self.button.on_press_maybe(message);
        self
    }

    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.button = self.button.width(width);
        self
    }
}

impl<'a, Message: Clone + 'a> From<Pressable<'a, Message>> for Element<'a, Message> {
    fn from(pressable: Pressable<'a, Message>) -> Self {
        glow(
            pressable.button,
            pressable.radius,
            pressable.tint,
            pressable.animate,
        )
    }
}

struct Glow<'a, Message> {
    content: Element<'a, Message>,
    radius: f32,
    tint: Tint,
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

    /// Follows the pointer: `over` is true only while it rests on an enabled button.
    fn pointer(&mut self, event: &Event, over: bool) {
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) if over => {
                self.pressed = true;
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Mouse(mouse::Event::CursorLeft) => {
                self.pressed = false;
            }
            _ => {}
        }
        self.hovered = over && !matches!(event, Event::Mouse(mouse::Event::CursorLeft));
        if !over {
            self.pressed = false;
        }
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
        // A disabled button shows the arrow, not the hand: no highlight and no dip.
        let over = cursor.is_over(layout.bounds())
            && self.content.as_widget().mouse_interaction(
                &tree.children[0],
                child(layout),
                cursor,
                viewport,
                renderer,
            ) == mouse::Interaction::Pointer;
        {
            let state = tree.state.downcast_mut::<State>();
            state.pointer(event, over);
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
            let alpha =
                self.tint.strength * (HOVER_ALPHA * state.hover + PRESS_ALPHA * state.press);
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
                        ..self.tint.color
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
    fn a_disabled_button_neither_glows_nor_dips() {
        let mut state = State::default();
        let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        // `over` is false for a disabled button even with the pointer on it.
        state.pointer(&press, false);
        assert!(!state.hovered && !state.pressed);
        assert!(state.settled(), "nothing to animate, so nothing ticks");
        state.pointer(&press, true);
        assert!(state.hovered && state.pressed);
        state.pointer(
            &Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            true,
        );
        assert!(state.hovered && !state.pressed);
    }

    #[test]
    fn filled_buttons_tint_toward_the_background() {
        use crate::style::Tokens;
        for light in [false, true] {
            let t = Tokens::new(light);
            let primary = Tint::for_variant(t, Variant::Primary);
            assert_eq!(primary.color, t.background);
            assert!(primary.strength > 1.0);
            let ghost = Tint::for_variant(t, Variant::Ghost);
            assert_eq!(ghost.color, t.foreground);
            // A highlight that matches the fill would be invisible.
            assert_ne!(primary.color, t.primary);
        }
        assert_eq!(
            Tint::for_variant(Tokens::new(false), Variant::Bare).strength,
            0.0
        );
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
