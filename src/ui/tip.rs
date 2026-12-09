//! Tooltips that fade in rather than pop.
//!
//! Iced's tooltip shows its bubble in an overlay that receives no events, so the bubble
//! can't time itself. [`tip`] wraps the whole tooltip in [`Timer`], which sees the
//! pointer arrive, waits out the same delay as the tooltip, then eases an opacity from 0
//! to 1 and shares it with the bubble ([`Bubble`]) through a cell. The bubble draws its
//! own card and text at that opacity and slides the last few pixels into place. Redraws
//! are asked for only during the fade; the pointer leaving hides the tooltip at once, as
//! iced (and macOS) do.

use iced::{
    Border, Color, Element, Event, Length, Rectangle, Size, Transformation, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Operation, Tree, tree},
    },
    widget::{container, text, tooltip},
    window,
};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

/// How long the bubble takes to fade in.
const FADE: Duration = Duration::from_millis(140);
/// How far the bubble travels into place as it fades in, in logical pixels.
const RISE: f32 = 4.0;

/// The card behind the words.
#[derive(Debug, Clone, Copy)]
pub struct Card {
    pub background: Color,
    pub border: Color,
    pub radius: f32,
}

/// `content` with `words` in a card below it after `delay`, fading in.
pub fn tip<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    words: &'a str,
    card: Card,
    delay: Duration,
    gap: f32,
    animate: bool,
) -> Element<'a, Message> {
    let shown = Rc::new(Cell::new(if animate { 0.0 } else { 1.0 }));
    let bubble = Element::new(Bubble {
        content: container(text(words).size(12)).padding([4, 8]).into(),
        card,
        shown: shown.clone(),
    });
    let tooltip = tooltip(content, bubble, tooltip::Position::Bottom)
        .gap(gap)
        .delay(delay);
    Element::new(Timer {
        content: tooltip.into(),
        delay,
        animate,
        shown,
    })
}

/// The bubble's opacity `since` the pointer arrived, for a tooltip shown after `delay`.
fn opacity(since: Duration, delay: Duration) -> f32 {
    let shown = since.saturating_sub(delay);
    (shown.as_secs_f32() / FADE.as_secs_f32()).clamp(0.0, 1.0)
}

struct Timer<'a, Message> {
    content: Element<'a, Message>,
    delay: Duration,
    animate: bool,
    shown: Rc<Cell<f32>>,
}

#[derive(Debug, Default)]
struct State {
    /// When the pointer arrived, while it stays.
    since: Option<Instant>,
}

impl State {
    fn opacity(&self, now: Instant, delay: Duration, animate: bool) -> f32 {
        match self.since {
            None => 0.0,
            Some(_) if !animate => 1.0,
            Some(at) => opacity(now.saturating_duration_since(at), delay),
        }
    }

    /// Whether frames are needed: the tooltip is open and still fading in.
    fn fading(&self, now: Instant, delay: Duration, animate: bool) -> bool {
        self.since
            .is_some_and(|at| now.saturating_duration_since(at) >= delay)
            && self.opacity(now, delay, animate) < 1.0
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Timer<'_, Message> {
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
        // Before the tooltip's own update, so this clock never starts after its own.
        if let Event::Mouse(_) | Event::Window(window::Event::RedrawRequested(_)) = event {
            let state = tree.state.downcast_mut::<State>();
            let now = Instant::now();
            if cursor.is_over(layout.bounds()) {
                state.since.get_or_insert(now);
            } else {
                state.since = None;
            }
            self.shown.set(state.opacity(now, self.delay, self.animate));
            if state.fading(now, self.delay, self.animate) {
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
        // The overlay draws after this: hand it the opacity for this very frame.
        let state = tree.state.downcast_ref::<State>();
        self.shown
            .set(state.opacity(Instant::now(), self.delay, self.animate));
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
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

/// The tooltip's card and words, drawn at the opacity its [`Timer`] shares.
struct Bubble<'a, Message> {
    content: Element<'a, Message>,
    card: Card,
    shown: Rc<Cell<f32>>,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Bubble<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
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
        let shown = self.shown.get();
        if shown <= 0.001 {
            return;
        }
        let fade = |color: Color| Color {
            a: color.a * shown,
            ..color
        };
        let rise = Transformation::translate(0.0, -RISE * (1.0 - shown));
        renderer.with_transformation(rise, |renderer| {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: layout.bounds(),
                    border: Border {
                        color: fade(self.card.border),
                        width: 1.0,
                        radius: self.card.radius.into(),
                    },
                    ..renderer::Quad::default()
                },
                fade(self.card.background),
            );
            let style = renderer::Style {
                text_color: fade(style.text_color),
            };
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                &style,
                layout,
                cursor,
                viewport,
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DELAY: Duration = Duration::from_millis(700);

    #[test]
    fn the_bubble_waits_then_fades_in() {
        assert_eq!(opacity(Duration::from_millis(300), DELAY), 0.0);
        assert_eq!(opacity(DELAY, DELAY), 0.0);
        let mid = opacity(DELAY + FADE / 2, DELAY);
        assert!(mid > 0.4 && mid < 0.6, "{mid}");
        assert_eq!(opacity(DELAY + FADE, DELAY), 1.0);
    }

    #[test]
    fn frames_only_while_fading() {
        let at = Instant::now();
        let state = State { since: Some(at) };
        assert!(
            !state.fading(at, DELAY, true),
            "the tooltip's own timer waits"
        );
        assert!(state.fading(at + DELAY, DELAY, true));
        assert!(!state.fading(at + DELAY + FADE, DELAY, true), "settled");
        assert!(
            !State::default().fading(at, DELAY, true),
            "pointer elsewhere"
        );
        assert!(
            !state.fading(at + DELAY, DELAY, false),
            "reduce motion: no fade"
        );
        assert_eq!(state.opacity(at, DELAY, false), 1.0);
    }
}
