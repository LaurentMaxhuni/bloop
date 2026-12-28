//! An on/off switch whose knob slides and whose track fades between its colours.
//!
//! Iced's `toggler` draws the knob straight from its value, so a flip jumps. [`Switch`]
//! has the same look (it takes its colours from `toggler::default`), the same layout
//! (track, then label, vertically centred) and the same behaviour (a press anywhere on it
//! flips it), but eases the knob across. It asks for redraws only while the knob moves.

use bloop::motion::{self, Spring};
use iced::{
    Background, Border, Color, Element, Event, Length, Rectangle, Size,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, renderer,
        widget::{Tree, tree},
    },
    widget::{text, toggler},
    window,
};
use std::time::Instant;

/// Track height, as iced's toggler; the track is twice as wide.
const SIZE: f32 = 16.0;
/// Space between the track and the label, as iced's toggler.
const SPACING: f32 = SIZE / 2.0;
/// The knob's travel, in percent of the track, so the spring's pixel-sized settle
/// thresholds suit it.
const TRAVEL: f32 = 100.0;
/// Quick and without overshoot: a knob that bounces past the end looks broken.
const KNOB_K: f32 = 520.0;

/// A switch showing `on`, styled like iced's default toggler.
pub fn switch<'a, Message>(on: bool, animate: bool) -> Switch<'a, Message> {
    Switch {
        on,
        label: None,
        text_size: None,
        on_toggle: None,
        animate,
    }
}

pub struct Switch<'a, Message> {
    on: bool,
    label: Option<text::Fragment<'a>>,
    text_size: Option<f32>,
    on_toggle: Option<Box<dyn Fn(bool) -> Message + 'a>>,
    animate: bool,
}

impl<'a, Message> Switch<'a, Message> {
    pub fn label(mut self, label: impl text::IntoFragment<'a>) -> Self {
        self.label = Some(label.into_fragment());
        self
    }

    pub fn text_size(mut self, size: impl Into<iced::Pixels>) -> Self {
        self.text_size = Some(size.into().0);
        self
    }

    pub fn on_toggle(mut self, on_toggle: impl Fn(bool) -> Message + 'a) -> Self {
        self.on_toggle = Some(Box::new(on_toggle));
        self
    }
}

impl<'a, Message: 'a> From<Switch<'a, Message>> for Element<'a, Message> {
    fn from(switch: Switch<'a, Message>) -> Self {
        let key = switch.label.as_deref().unwrap_or_default().to_owned();
        let label = switch.label.map(|label| {
            let mut label = text(label);
            if let Some(size) = switch.text_size {
                label = label.size(size);
            }
            Element::from(label)
        });
        Element::new(Knob {
            on: switch.on,
            label,
            on_toggle: switch.on_toggle,
            animate: switch.animate,
            key,
        })
    }
}

struct Knob<'a, Message> {
    on: bool,
    label: Option<Element<'a, Message>>,
    on_toggle: Option<Box<dyn Fn(bool) -> Message + 'a>>,
    animate: bool,
    /// Tells this switch from another one that inherits its place in the tree.
    key: String,
}

#[derive(Debug)]
struct State {
    knob: Spring,
    hovered: bool,
    last: Option<Instant>,
    key: String,
}

impl State {
    fn new(on: bool, key: String) -> Self {
        State {
            knob: Spring::new(goal(on)),
            hovered: false,
            last: None,
            key,
        }
    }

    /// Points the knob at `on`. Another switch taking this one's place (a page change)
    /// starts where it is instead of sliding over from the old one's value.
    fn aim(&mut self, on: bool, key: &str, animate: bool) {
        if self.key != key {
            *self = State::new(on, key.to_owned());
        }
        self.knob.target = goal(on);
        if !animate {
            self.knob.snap();
        }
    }

    fn advance(&mut self, dt: f32) {
        self.knob.step(KNOB_K, motion::CRITICAL, dt);
    }

    fn settled(&self) -> bool {
        self.knob.settled() && self.knob.value == self.knob.target
    }

    /// How far across the knob is, 0 (off) to 1 (on).
    fn progress(&self) -> f32 {
        (self.knob.value / TRAVEL).clamp(0.0, 1.0)
    }
}

fn goal(on: bool) -> f32 {
    if on { TRAVEL } else { 0.0 }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Knob<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::new(self.on, self.key.clone()))
    }

    fn children(&self) -> Vec<Tree> {
        self.label.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        match &self.label {
            Some(label) => tree.diff_children(std::slice::from_ref(label)),
            None => tree.children.clear(),
        }
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let spacing = if self.label.is_some() { SPACING } else { 0.0 };
        layout::next_to_each_other(
            limits,
            spacing,
            |_| layout::Node::new(Size::new(2.0 * SIZE, SIZE)),
            |limits| match (&mut self.label, tree.children.first_mut()) {
                (Some(label), Some(tree)) => label.as_widget_mut().layout(tree, renderer, limits),
                _ => layout::Node::new(Size::ZERO),
            },
        )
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
        let over = cursor.is_over(layout.bounds());
        if let Some(on_toggle) = &self.on_toggle
            && over
            && matches!(
                event,
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            )
        {
            shell.publish(on_toggle(!self.on));
            shell.capture_event();
        }
        let state = tree.state.downcast_mut::<State>();
        state.aim(self.on, &self.key, self.animate);
        if state.hovered != over {
            // The knob's colour follows the pointer, as the toggler's does.
            state.hovered = over;
            shell.request_redraw();
        }
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            let dt = state.last.map_or(1.0 / 60.0, |last| {
                now.saturating_duration_since(last).as_secs_f32()
            });
            state.advance(dt);
            state.last = (!state.settled()).then_some(*now);
        }
        if !state.settled() {
            if state.last.is_none() {
                state.last = Some(Instant::now());
            }
            shell.request_redraw();
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if !cursor.is_over(layout.bounds()) {
            mouse::Interaction::default()
        } else if self.on_toggle.is_some() {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::NotAllowed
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
        let state = tree.state.downcast_ref::<State>();
        let mut children = layout.children();
        let Some(track) = children.next() else {
            return;
        };
        if let (Some(label), Some(label_layout), Some(label_tree)) =
            (&self.label, children.next(), tree.children.first())
        {
            label.as_widget().draw(
                label_tree,
                renderer,
                theme,
                style,
                label_layout,
                cursor,
                viewport,
            );
        }
        let status = |is_toggled| {
            if self.on_toggle.is_none() {
                toggler::Status::Disabled { is_toggled }
            } else if state.hovered {
                toggler::Status::Hovered { is_toggled }
            } else {
                toggler::Status::Active { is_toggled }
            }
        };
        let (off, on) = (
            toggler::default(theme, status(false)),
            toggler::default(theme, status(true)),
        );
        let p = state.progress();
        let bounds = track.bounds();
        let radius = bounds.height / 2.0;
        renderer.fill_quad(
            renderer::Quad {
                bounds,
                border: Border {
                    radius: radius.into(),
                    ..Border::default()
                },
                ..renderer::Quad::default()
            },
            crate::style::mix(colour(off.background), colour(on.background), p),
        );
        let padding = (off.padding_ratio * bounds.height).round();
        let side = bounds.height - 2.0 * padding;
        renderer.fill_quad(
            renderer::Quad {
                bounds: Rectangle {
                    x: bounds.x + padding + p * (bounds.width - bounds.height),
                    y: bounds.y + padding,
                    width: side,
                    height: side,
                },
                border: Border {
                    radius: radius.into(),
                    ..Border::default()
                },
                ..renderer::Quad::default()
            },
            crate::style::mix(colour(off.foreground), colour(on.foreground), p),
        );
    }
}

fn colour(background: Background) -> Color {
    match background {
        Background::Color(color) => color,
        Background::Gradient(_) => Color::TRANSPARENT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_knob_slides_across_and_settles() {
        let mut state = State::new(false, "Weather".into());
        state.aim(true, "Weather", true);
        state.advance(1.0 / 60.0);
        let p = state.progress();
        assert!(p > 0.0 && p < 1.0, "slides, not jumps: {p}");
        for _ in 0..60 {
            state.advance(1.0 / 60.0);
        }
        assert!(state.settled(), "stops asking for frames");
        assert_eq!(state.progress(), 1.0);
    }

    #[test]
    fn reduce_motion_flips_at_once() {
        let mut state = State::new(false, "Weather".into());
        state.aim(true, "Weather", false);
        assert!(state.settled());
        assert_eq!(state.progress(), 1.0);
    }

    #[test]
    fn a_new_switch_in_the_same_place_does_not_slide() {
        let mut state = State::new(false, "Weather".into());
        state.aim(true, "Start with Windows", true);
        assert!(state.settled(), "another switch starts at its own value");
        assert_eq!(state.progress(), 1.0);
    }
}
