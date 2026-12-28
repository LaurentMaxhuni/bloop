//! A draw-only transform for the chat's micro-animations.
//!
//! [`appear`] draws its content moved, scaled and faded by a [`Look`] the app computes
//! from its own springs (see `chat_motion`), so the widget holds no state and replays
//! nothing on a view rebuild. Layout never changes, so scrolling and hit-testing stay put.
//!
//! Iced has no group opacity, so a fade is a veil: a quad in the colour of the surface
//! underneath, drawn in its own layer (within a layer Iced draws quads before text, so a
//! veil in the same layer would leave the text showing). At rest the content draws
//! directly, with no layers.

use iced::{
    Border, Color, Element, Event, Length, Rectangle, Size, Transformation, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Operation, Tree},
    },
};

/// How the content is drawn this frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// Moves the content, in logical pixels.
    pub offset: Vector,
    /// Scales the content about the anchor.
    pub scale: f32,
    /// 0 is hidden under the veil, 1 fully shown.
    pub alpha: f32,
}

impl Look {
    pub const REST: Look = Look {
        offset: Vector::ZERO,
        scale: 1.0,
        alpha: 1.0,
    };

    /// Nothing of the content shows, so it takes no pointer, tooltip or click either.
    pub fn hidden(&self) -> bool {
        self.alpha <= 0.001 || self.scale <= 0.001
    }

    pub fn at_rest(&self) -> bool {
        self.offset.x.abs() < 0.01
            && self.offset.y.abs() < 0.01
            && (self.scale - 1.0).abs() < 0.001
            && self.alpha >= 0.999
    }
}

/// Wraps `content`; set the look, anchor, veil and clip with the builder methods.
pub fn appear<'a, Message>(content: impl Into<Element<'a, Message>>) -> Appear<'a, Message> {
    Appear {
        content: content.into(),
        look: Look::REST,
        anchor: (0.5, 0.5),
        veil: Color::TRANSPARENT,
        radius: 0.0,
        reach: None,
    }
}

pub struct Appear<'a, Message> {
    content: Element<'a, Message>,
    look: Look,
    /// The scale's fixed point, as fractions of the width and height.
    anchor: (f32, f32),
    veil: Color,
    radius: f32,
    /// Clips the moving content to its own bounds plus this many pixels below them
    /// (normally the gap before the next item). `None` doesn't clip.
    reach: Option<f32>,
}

impl<'a, Message> Appear<'a, Message> {
    pub fn look(mut self, look: Look) -> Self {
        self.look = look;
        self
    }

    pub fn anchor(mut self, x: f32, y: f32) -> Self {
        self.anchor = (x, y);
        self
    }

    /// The surface colour under the content, and the corner radius the veil keeps.
    pub fn veil(mut self, color: Color, radius: f32) -> Self {
        self.veil = color;
        self.radius = radius;
        self
    }

    pub fn clip(mut self, reach: f32) -> Self {
        self.reach = Some(reach);
        self
    }

    fn transformation(&self, bounds: Rectangle) -> Transformation {
        let x = bounds.x + bounds.width * self.anchor.0;
        let y = bounds.y + bounds.height * self.anchor.1;
        let scale = self.look.scale.max(0.0);
        Transformation::translate(x + self.look.offset.x, y + self.look.offset.y)
            * Transformation::scale(scale)
            * Transformation::translate(-x, -y)
    }
}

impl<'a, Message: 'a> From<Appear<'a, Message>> for Element<'a, Message> {
    fn from(appear: Appear<'a, Message>) -> Self {
        Element::new(appear)
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Appear<'_, Message> {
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
        if self.look.hidden() {
            return;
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
        let draw_content = |renderer: &mut iced::Renderer| {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                child(layout),
                cursor,
                viewport,
            );
        };
        if self.look.at_rest() {
            draw_content(renderer);
            return;
        }
        if self.look.hidden() {
            return;
        }
        let bounds = layout.bounds();
        let transform = self.transformation(bounds);
        // A layer inside a scrollable isn't clipped by it, so every clip meets the viewport.
        let clip = match self.reach {
            Some(reach) => Rectangle {
                height: bounds.height + reach.max(0.0),
                ..bounds
            }
            .intersection(viewport),
            None => Some(*viewport),
        };
        let Some(clip) = clip else {
            return;
        };
        let moved = |renderer: &mut iced::Renderer| {
            renderer.with_transformation(transform, draw_content);
            let veil = 1.0 - self.look.alpha.clamp(0.0, 1.0);
            if veil > 0.001 {
                renderer.with_layer(clip, |renderer| {
                    renderer.with_transformation(transform, |renderer| {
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
                                a: self.veil.a * veil,
                                ..self.veil
                            },
                        );
                    });
                });
            }
        };
        if self.reach.is_some() {
            renderer.with_layer(clip, moved);
        } else {
            moved(renderer);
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
        if self.look.hidden() {
            return mouse::Interaction::None;
        }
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
        if self.look.hidden() {
            return None;
        }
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
    fn rest_is_only_the_identity() {
        assert!(Look::REST.at_rest());
        for look in [
            Look {
                alpha: 0.5,
                ..Look::REST
            },
            Look {
                scale: 0.96,
                ..Look::REST
            },
            Look {
                offset: Vector::new(0.0, 4.0),
                ..Look::REST
            },
        ] {
            assert!(!look.at_rest(), "{look:?}");
            assert!(!look.hidden(), "{look:?}");
        }
        for look in [
            Look {
                alpha: 0.0,
                ..Look::REST
            },
            Look {
                scale: 0.0,
                ..Look::REST
            },
        ] {
            assert!(look.hidden(), "{look:?}");
        }
    }

    #[test]
    fn scales_about_the_anchor() {
        let bounds = Rectangle::new(iced::Point::new(10.0, 20.0), Size::new(100.0, 40.0));
        let appear = appear::<()>(iced::widget::Space::new())
            .look(Look {
                scale: 0.5,
                ..Look::REST
            })
            .anchor(1.0, 1.0);
        let moved = bounds * appear.transformation(bounds);
        // The bottom-right corner stays where it was.
        assert!((moved.x + moved.width - 110.0).abs() < 0.01, "{moved:?}");
        assert!((moved.y + moved.height - 60.0).abs() < 0.01, "{moved:?}");
        assert!((moved.width - 50.0).abs() < 0.01);
    }
}
