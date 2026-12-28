//! The app window's page change: the new page rises a few pixels into place while a veil
//! of the window background lifts off it, like the notch's slide change.
//!
//! [`page`] is keyed by the page shown; when the key changes, the content starts
//! [`RISE`] pixels low and springs up. The motion is a draw-time transform clipped to the
//! page's bounds, so nothing re-lays out per frame and the notch's frame loop isn't
//! involved. Redraws are asked for only while it moves.

use bloop::motion::{self, Spring};
use iced::{
    Color, Element, Event, Length, Rectangle, Size, Transformation, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Operation, Tree, tree},
    },
    window,
};
use std::time::Instant;

/// How far below its place a new page starts, in logical pixels.
const RISE: f32 = 14.0;
/// Quick and without overshoot, like the notch's slide change.
const PAGE_K: f32 = 420.0;
/// The veil's opacity at the start of the change.
const VEIL: f32 = 0.9;

/// `content` showing page `key`, moving in whenever `key` changes.
pub fn page<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    key: u64,
    veil: Color,
    animate: bool,
) -> Element<'a, Message> {
    Element::new(Page {
        content: content.into(),
        key,
        veil,
        animate,
    })
}

struct Page<'a, Message> {
    content: Element<'a, Message>,
    key: u64,
    veil: Color,
    animate: bool,
}

#[derive(Debug)]
struct State {
    key: u64,
    offset: Spring,
    last: Option<Instant>,
}

impl State {
    fn new(key: u64) -> Self {
        State {
            key,
            offset: Spring::new(0.0),
            last: None,
        }
    }

    /// Starts the rise when the page changed; the first page shows in place.
    fn show(&mut self, key: u64, animate: bool) {
        if key != self.key {
            self.key = key;
            self.last = None;
            self.offset = Spring::new(0.0);
            if animate {
                self.offset.value = RISE;
            }
        }
    }

    fn advance(&mut self, dt: f32) {
        self.offset.step(PAGE_K, motion::CRITICAL, dt);
    }

    fn settled(&self) -> bool {
        self.offset.value == self.offset.target
    }

    /// The veil's opacity: full at the start, gone as the page lands.
    fn veil(&self) -> f32 {
        (self.offset.value / RISE).clamp(0.0, 1.0) * VEIL
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Page<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::new(self.key))
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.state
            .downcast_mut::<State>()
            .show(self.key, self.animate);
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
        {
            let state = tree.state.downcast_mut::<State>();
            if let Event::Window(window::Event::RedrawRequested(now)) = event {
                if let Some(last) = state.last {
                    state.advance(now.saturating_duration_since(last).as_secs_f32());
                }
                state.last = (!state.settled()).then_some(*now);
            }
            if !self.animate {
                state.offset.snap();
            }
            if !state.settled() {
                shell.request_redraw();
            }
        }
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
        if state.settled() {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
            );
            return;
        }
        renderer.with_layer(bounds, |renderer| {
            let offset = state.offset.value;
            renderer.with_transformation(Transformation::translate(0.0, offset), |renderer| {
                self.content.as_widget().draw(
                    &tree.children[0],
                    renderer,
                    theme,
                    style,
                    layout,
                    cursor,
                    viewport,
                );
            });
            // Its own layer: within one, Iced draws quads before text (see `appear`).
            renderer.with_layer(bounds, |renderer| {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds,
                        ..renderer::Quad::default()
                    },
                    Color {
                        a: self.veil.a * state.veil(),
                        ..self.veil
                    },
                );
            });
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
    fn a_new_page_rises_into_place_and_settles() {
        let mut state = State::new(0);
        state.show(0, true);
        assert!(state.settled(), "the first page shows in place");
        state.show(3, true);
        assert_eq!(state.offset.value, RISE);
        assert!(state.veil() > 0.0);
        state.advance(1.0 / 60.0);
        assert!(state.offset.value > 0.0 && state.offset.value < RISE);
        for _ in 0..60 {
            state.advance(1.0 / 60.0);
        }
        assert!(state.settled(), "stops asking for frames");
        assert_eq!(state.veil(), 0.0);
    }

    /// Draws white words on black, off screen, and returns the brightest pixel.
    #[cfg(windows)]
    fn brightest(offset: f32) -> u8 {
        use iced::advanced::renderer::Headless;
        let mut renderer = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(<iced::Renderer as Headless>::new(
                iced::Font::DEFAULT,
                16.0.into(),
                Some("tiny-skia"),
            ))
            .expect("the software renderer needs no GPU");
        let mut element: Element<'_, ()> =
            page(iced::widget::text("HHHH").size(40), 0, Color::BLACK, true);
        let mut tree = Tree::new(&element);
        tree.state.downcast_mut::<State>().offset.value = offset;
        let size = Size::new(160.0, 80.0);
        let node = element.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, size),
        );
        element.as_widget().draw(
            &tree,
            &mut renderer,
            &iced::Theme::Dark,
            &renderer::Style {
                text_color: Color::WHITE,
            },
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &Rectangle::with_size(size),
        );
        let pixels = renderer.screenshot(Size::new(160, 80), 1.0, Color::BLACK);
        pixels
            .chunks_exact(4)
            .map(|p| p[0].max(p[1]).max(p[2]))
            .max()
            .unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn the_veil_covers_the_words_of_a_new_page() {
        assert!(brightest(0.0) > 200, "a settled page shows its words");
        let starting = brightest(RISE);
        assert!(starting < 100, "words show through the veil: {starting}");
    }

    #[test]
    fn reduce_motion_switches_at_once() {
        let mut state = State::new(0);
        state.show(2, false);
        assert!(state.settled());
        assert_eq!(state.veil(), 0.0);
    }
}
