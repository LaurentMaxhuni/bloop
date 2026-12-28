//! One line of text that ends in "…" when it doesn't fit.
//!
//! Iced can only wrap or cut text, and a cut lands in the middle of a letter. [`Ellipsis`]
//! measures the words when it is laid out and keeps as many characters as fit with the "…".
//! The result is kept in the widget tree, so nothing is measured again until the words, the
//! look or the width change.

use iced::{
    Color, Element, Font, Length, Pixels, Rectangle, Size,
    advanced::{
        Layout, Text, Widget, layout, mouse, renderer,
        text::{self, Paragraph as _, Renderer as _},
        widget::{Tree, tree},
    },
};

type Paragraph = <iced::Renderer as text::Renderer>::Paragraph;

/// `words` on one line, as wide as they are, or shortened to the width there is.
pub fn ellipsis(words: &str) -> Ellipsis<'_> {
    Ellipsis {
        words,
        size: 14.0,
        font: crate::style::REGULAR,
        color: None,
        reserve: 0.0,
    }
}

pub struct Ellipsis<'a> {
    words: &'a str,
    size: f32,
    font: Font,
    color: Option<Color>,
    reserve: f32,
}

impl Ellipsis<'_> {
    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub fn font(mut self, font: Font) -> Self {
        self.font = font;
        self
    }

    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    /// Leaves this much of the width free for what follows in the row. A row gives its
    /// first item all the room it asks for, so a long title would push the rest out.
    pub fn reserve(mut self, reserve: f32) -> Self {
        self.reserve = reserve;
        self
    }

    fn paragraph(&self, words: &str) -> Paragraph {
        Paragraph::with_text(Text {
            content: words,
            bounds: Size::INFINITE,
            size: Pixels(self.size),
            line_height: text::LineHeight::default(),
            font: self.font,
            align_x: text::Alignment::Left,
            align_y: iced::alignment::Vertical::Top,
            shaping: text::Shaping::Advanced,
            wrapping: text::Wrapping::None,
        })
    }

    /// The words, or the longest start of them that fits in `width` with a "…".
    fn fit(&self, width: f32) -> (String, Paragraph) {
        // One line, whatever the player sends.
        let words = self.words.lines().next().unwrap_or_default();
        let whole = self.paragraph(words);
        if whole.min_width() <= width {
            return (words.to_owned(), whole);
        }
        let ends: Vec<usize> = words.char_indices().map(|(at, _)| at).collect();
        let cut = |end: usize| format!("{}…", words[..end].trim_end());
        // The most characters that fit; none leaves the "…" alone.
        let (mut low, mut high) = (0, ends.len());
        while high - low > 1 {
            let middle = (low + high) / 2;
            if self.paragraph(&cut(ends[middle])).min_width() <= width {
                low = middle;
            } else {
                high = middle;
            }
        }
        let shown = cut(ends.get(low).copied().unwrap_or(0));
        let paragraph = self.paragraph(&shown);
        (shown, paragraph)
    }
}

/// What a line was last fitted for.
#[derive(Debug, Clone, PartialEq)]
struct Key {
    words: String,
    size: f32,
    font: Font,
    width: f32,
}

#[derive(Default)]
struct State {
    fitted: Option<(Key, String, Paragraph)>,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Ellipsis<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        let width = (limits.max().width - self.reserve).max(0.0);
        let same = state.fitted.as_ref().is_some_and(|(key, ..)| {
            key.words == self.words
                && key.size == self.size
                && key.font == self.font
                && key.width == width
        });
        if !same {
            let (shown, paragraph) = self.fit(width);
            let key = Key {
                words: self.words.to_owned(),
                size: self.size,
                font: self.font,
                width,
            };
            state.fitted = Some((key, shown, paragraph));
        }
        let size = state
            .fitted
            .as_ref()
            .map_or(Size::ZERO, |(.., paragraph)| paragraph.min_bounds());
        layout::Node::new(Size::new(size.width.min(width), size.height))
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        if let Some((.., paragraph)) = &tree.state.downcast_ref::<State>().fitted {
            renderer.fill_paragraph(
                paragraph,
                layout.position(),
                self.color.unwrap_or(style.text_color),
                *viewport,
            );
        }
    }
}

impl<'a, Message: 'a> From<Ellipsis<'a>> for Element<'a, Message> {
    fn from(ellipsis: Ellipsis<'a>) -> Self {
        Element::new(ellipsis)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_words_end_in_an_ellipsis_that_fits() {
        let title = "TKANDZ - NUMBER ONE [Official Video]";
        let line = ellipsis(title).size(15.0);
        let full = line.paragraph(title).min_width();
        assert_eq!(line.fit(full).0, title, "just fits");
        for width in [full - 1.0, 180.0, 90.0, 40.0] {
            let (shown, paragraph) = line.fit(width);
            assert!(paragraph.min_width() <= width, "{shown:?} in {width}");
            let kept = shown.strip_suffix('…').expect("marked as cut");
            assert!(title.starts_with(kept) && !kept.is_empty());
            assert!(!kept.ends_with(' '), "no gap before the mark: {shown:?}");
            // And no shorter than it has to be.
            let next = title[kept.len()..].trim_start().chars().next().unwrap();
            let at = title[kept.len()..].find(next).unwrap() + kept.len() + next.len_utf8();
            let longer = format!("{}…", &title[..at]);
            assert!(line.paragraph(&longer).min_width() > width, "{longer:?}");
        }
    }

    #[test]
    fn odd_words_are_safe() {
        assert_eq!(ellipsis("").fit(50.0).0, "");
        assert_eq!(ellipsis("Song").fit(0.0).0, "…");
        assert_eq!(ellipsis("first\nsecond").fit(500.0).0, "first");
        // Cut between characters, never inside one.
        let (shown, _) = ellipsis("音楽を聴きながら作業するためのプレイリスト").fit(80.0);
        assert!(shown.ends_with('…'));
    }

    #[cfg(windows)]
    #[test]
    fn a_long_title_leaves_room_for_what_follows() {
        use iced::{
            advanced::renderer::Headless,
            widget::{Space, row},
        };
        let renderer = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(<iced::Renderer as Headless>::new(
                Font::DEFAULT,
                16.0.into(),
                Some("tiny-skia"),
            ))
            .expect("the software renderer needs no GPU");
        for title in ["Song", "TKANDZ - NUMBER ONE [Official Video]"] {
            let mut element: Element<'_, ()> = row![
                ellipsis(title).size(15.0).reserve(17.0),
                Space::new().width(11).height(10)
            ]
            .spacing(6)
            .into();
            let mut tree = Tree::new(&element);
            let node = element.as_widget_mut().layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, Size::new(180.0, 40.0)),
            );
            let [words, after] = node.children() else {
                panic!("two items");
            };
            assert_eq!(after.bounds().width, 11.0, "{title}");
            assert!(after.bounds().x + 11.0 <= 180.0, "{title}");
            assert!((after.bounds().x - words.bounds().width - 6.0).abs() < 0.01);
        }
    }
}
