//! shadcn/ui "neutral" design tokens and widget styles for the notch.

use iced::{
    Background, Border, Color, Font, Shadow, Theme, Vector,
    font::{Family, Weight},
    widget::{button, container, overlay::menu, pick_list, scrollable, text_editor, text_input},
};

pub const REGULAR: Font = Font {
    family: Family::Name("Segoe UI Variable"),
    ..Font::DEFAULT
};
pub const MEDIUM: Font = Font {
    family: Family::Name("Segoe UI Variable"),
    weight: Weight::Semibold,
    ..Font::DEFAULT
};

/// Lets the text engine use the interface font's heavier weights. Segoe UI Variable is one
/// file listed at weight 400, and the engine takes the named family only at an exact weight,
/// so semibold and bold would fall back to Segoe UI. Listing the same file again at those
/// weights is enough: the engine sets the font's weight axis from the weight asked for.
/// Call before any text is laid out. Does nothing without the font (Windows 10, Linux).
pub fn load_weights() {
    use iced::advanced::graphics::text::{cosmic_text::Weight, font_system};
    let Family::Name(family) = REGULAR.family else {
        return;
    };
    let Ok(mut fonts) = font_system().write() else {
        return;
    };
    let db = fonts.raw().db_mut();
    let faces: Vec<_> = db
        .faces()
        .filter(|face| face.families.iter().any(|(name, _)| name == family))
        .cloned()
        .collect();
    let Some(regular) = faces.iter().find(|face| face.weight == Weight::NORMAL) else {
        return;
    };
    for weight in [Weight::SEMIBOLD, Weight::BOLD] {
        if !faces.iter().any(|face| face.weight == weight) {
            let mut face = regular.clone();
            face.weight = weight;
            db.push_face_info(face);
        }
    }
}

/// Corner radius used by shadcn `rounded-md` controls.
pub const RADIUS: f32 = 8.0;

const fn hex(rgb: u32) -> Color {
    Color::from_rgb(
        ((rgb >> 16) & 0xff) as f32 / 255.0,
        ((rgb >> 8) & 0xff) as f32 / 255.0,
        (rgb & 0xff) as f32 / 255.0,
    )
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tokens {
    pub background: Color,
    pub foreground: Color,
    pub muted_foreground: Color,
    pub border: Color,
    pub ring: Color,
    pub primary: Color,
    pub primary_foreground: Color,
    pub secondary: Color,
    pub accent: Color,
    pub destructive: Color,
}

impl Tokens {
    /// The theme with an accent colour on buttons and focus rings; Neutral is today's look.
    pub fn with_accent(light: bool, accent: bloop::config::Accent) -> Self {
        let mut t = Self::new(light);
        if let Some(rgb) = accent.rgb() {
            t.primary = hex(rgb);
            t.ring = hex(rgb);
            t.primary_foreground = hex(0xffffff);
        }
        t
    }

    pub const fn new(light: bool) -> Self {
        if light {
            Self {
                background: hex(0xffffff),
                foreground: hex(0x0a0a0a),
                muted_foreground: hex(0x737373),
                border: hex(0xe5e5e5),
                ring: hex(0xa3a3a3),
                primary: hex(0x171717),
                primary_foreground: hex(0xfafafa),
                secondary: hex(0xf5f5f5),
                accent: hex(0xf5f5f5),
                destructive: hex(0xdc2626),
            }
        } else {
            Self {
                background: hex(0x0a0a0a),
                foreground: hex(0xfafafa),
                muted_foreground: hex(0xa3a3a3),
                border: hex(0x262626),
                ring: hex(0x737373),
                primary: hex(0xfafafa),
                primary_foreground: hex(0x171717),
                secondary: hex(0x262626),
                accent: hex(0x262626),
                destructive: hex(0xf87171),
            }
        }
    }
}

impl Tokens {
    /// Every token blended from `a` (at 0) to `b` (at 1), for the theme crossfade.
    /// The ends return `a` and `b` exactly, so a settled theme draws today's colours.
    pub fn lerp(a: Self, b: Self, t: f32) -> Self {
        if t <= 0.0 {
            return a;
        }
        if t >= 1.0 {
            return b;
        }
        Self {
            background: mix(a.background, b.background, t),
            foreground: mix(a.foreground, b.foreground, t),
            muted_foreground: mix(a.muted_foreground, b.muted_foreground, t),
            border: mix(a.border, b.border, t),
            ring: mix(a.ring, b.ring, t),
            primary: mix(a.primary, b.primary, t),
            primary_foreground: mix(a.primary_foreground, b.primary_foreground, t),
            secondary: mix(a.secondary, b.secondary, t),
            accent: mix(a.accent, b.accent, t),
            destructive: mix(a.destructive, b.destructive, t),
        }
    }
}

/// `a` blended toward `b` by `t`; `t` of 0 and 1 give `a` and `b` exactly.
pub fn blend(a: Color, b: Color, t: f32) -> Color {
    if t <= 0.0 {
        a
    } else if t >= 1.0 {
        b
    } else {
        mix(a, b, t)
    }
}

pub fn mix(a: Color, b: Color, t: f32) -> Color {
    Color::from_rgba(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

fn fade(color: Color, alpha: f32) -> Color {
    Color {
        a: color.a * alpha,
        ..color
    }
}

fn border(color: Color, width: f32) -> Border {
    Border {
        color,
        width,
        radius: RADIUS.into(),
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Variant {
    Primary,
    Secondary,
    Outline,
    Ghost,
    Destructive,
    /// Invisible chrome used for the clickable compact notch.
    Bare,
}

pub fn btn(t: Tokens, variant: Variant) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let (background, text_color, edge) = match variant {
            Variant::Primary => (
                Some(if hovered {
                    mix(t.primary, t.background, 0.12)
                } else {
                    t.primary
                }),
                t.primary_foreground,
                Color::TRANSPARENT,
            ),
            Variant::Secondary => (
                Some(if hovered {
                    mix(t.secondary, t.foreground, 0.06)
                } else {
                    t.secondary
                }),
                t.foreground,
                Color::TRANSPARENT,
            ),
            Variant::Outline => (
                Some(if hovered { t.accent } else { t.background }),
                t.foreground,
                t.border,
            ),
            Variant::Ghost => (
                hovered.then_some(t.accent),
                if hovered {
                    t.foreground
                } else {
                    t.muted_foreground
                },
                Color::TRANSPARENT,
            ),
            Variant::Destructive => (
                Some(if hovered {
                    mix(t.destructive, t.background, 0.15)
                } else {
                    t.destructive
                }),
                hex(0xffffff),
                Color::TRANSPARENT,
            ),
            Variant::Bare => (None, t.foreground, Color::TRANSPARENT),
        };
        let alpha = if matches!(status, button::Status::Disabled) {
            0.5
        } else {
            1.0
        };
        button::Style {
            background: background.map(|c| Background::Color(fade(c, alpha))),
            text_color: fade(text_color, alpha),
            border: border(fade(edge, alpha), 1.0),
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

pub fn input(t: Tokens) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_, status| text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: border(
            match status {
                text_input::Status::Focused { .. } => t.ring,
                _ => t.border,
            },
            1.0,
        ),
        icon: t.muted_foreground,
        placeholder: t.muted_foreground,
        value: t.foreground,
        selection: fade(t.ring, 0.45),
    }
}

/// `input` whose border stays at rest when focused: [`crate::ui`]'s focus ring fades the
/// ring colour in over it instead.
pub fn input_calm(t: Tokens) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |theme, status| {
        let status = match status {
            text_input::Status::Focused { .. } => text_input::Status::Active,
            other => other,
        };
        input(t)(theme, status)
    }
}

/// A text input without chrome, used inside the composer card.
pub fn bare_input(t: Tokens) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |theme, status| text_input::Style {
        border: Border::default(),
        ..input(t)(theme, status)
    }
}

pub fn editor(t: Tokens) -> impl Fn(&Theme, text_editor::Status) -> text_editor::Style {
    move |_, status| text_editor::Style {
        background: Background::Color(Color::TRANSPARENT),
        border: border(
            if matches!(status, text_editor::Status::Focused { .. }) {
                t.ring
            } else {
                t.border
            },
            1.0,
        ),
        placeholder: t.muted_foreground,
        value: t.foreground,
        selection: fade(t.ring, 0.45),
    }
}

/// `editor` whose border stays at rest when focused, for a fading focus ring.
pub fn editor_calm(t: Tokens) -> impl Fn(&Theme, text_editor::Status) -> text_editor::Style {
    move |theme, status| {
        let status = match status {
            text_editor::Status::Focused { .. } => text_editor::Status::Active,
            other => other,
        };
        editor(t)(theme, status)
    }
}

pub fn select(t: Tokens) -> impl Fn(&Theme, pick_list::Status) -> pick_list::Style {
    move |_, status| pick_list::Style {
        text_color: t.foreground,
        placeholder_color: t.muted_foreground,
        handle_color: t.muted_foreground,
        // The hover is a fading glow around the select (see `ui::glow`), not a jump.
        background: Background::Color(Color::TRANSPARENT),
        border: border(
            if matches!(status, pick_list::Status::Opened { .. }) {
                t.ring
            } else {
                t.border
            },
            1.0,
        ),
    }
}

pub fn menu(t: Tokens) -> impl Fn(&Theme) -> menu::Style {
    move |_| menu::Style {
        background: Background::Color(t.background),
        border: border(t.border, 1.0),
        text_color: t.foreground,
        selected_text_color: t.foreground,
        selected_background: Background::Color(t.accent),
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, 0.18),
            offset: Vector::new(0.0, 4.0),
            blur_radius: 12.0,
        },
    }
}

pub fn scroll(t: Tokens) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    move |theme, status| {
        let mut style = scrollable::default(theme, status);
        let rail = scrollable::Rail {
            background: None,
            border: Border::default(),
            scroller: scrollable::Scroller {
                background: Background::Color(t.border),
                border: Border {
                    radius: 999.0.into(),
                    ..Border::default()
                },
            },
        };
        style.container = container::Style::default();
        style.vertical_rail = rail;
        style.horizontal_rail = rail;
        style
    }
}

/// The inset surface of the notch's tabs and cards.
pub fn notch_surface(light: bool) -> Color {
    hex(if light { 0xf5f5f5 } else { 0x151517 })
}

/// A borderless rounded surface inside the notch, like the island's own tiles.
pub fn tile(fill: Color, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(fill.into()),
        border: Border {
            radius: radius.into(),
            ..Border::default()
        },
        ..Default::default()
    }
}

/// `btn` that keeps its resting look under the pointer, for buttons inside a glow
/// (`ui::glow`), which animates the hover and press instead. Disabled still dims.
pub fn btn_calm(
    t: Tokens,
    variant: Variant,
    radius: f32,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    let base = btn(t, variant);
    move |theme, status| {
        let status = match status {
            button::Status::Hovered | button::Status::Pressed => button::Status::Active,
            other => other,
        };
        let mut style = base(theme, status);
        style.border.radius = radius.into();
        style
    }
}

/// A slim rounded slider for the notch: a thin `fill` up to the value over a `rail`, no
/// knob at rest; under the pointer the rail thickens and a small knob appears.
pub fn slim_slider(
    fill: Color,
    rail: Color,
) -> impl Fn(&Theme, iced::widget::slider::Status) -> iced::widget::slider::Style {
    use iced::widget::slider;
    move |_, status| {
        let (width, knob) = match status {
            slider::Status::Active => (4.0, 0.0),
            slider::Status::Hovered => (6.0, 5.0),
            slider::Status::Dragged => (6.0, 6.0),
        };
        slider::Style {
            rail: slider::Rail {
                backgrounds: (fill.into(), rail.into()),
                width,
                border: Border {
                    radius: (width / 2.0).into(),
                    ..Border::default()
                },
            },
            handle: slider::Handle {
                shape: slider::HandleShape::Circle { radius: knob },
                background: fill.into(),
                border_width: 0.0,
                border_color: Color::TRANSPARENT,
            },
        }
    }
}

/// The raised fill behind the selected tab: a step brighter than [`notch_surface`].
pub fn notch_raised(light: bool) -> Color {
    hex(if light { 0xffffff } else { 0x2a2a2d })
}

/// Corner radius of [`card`].
pub const CARD_RADIUS: f32 = 12.0;

/// A shadcn card / alert surface.
pub fn card(t: Tokens, fill: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(fill.into()),
        border: Border {
            color: t.border,
            width: 1.0,
            radius: CARD_RADIUS.into(),
        },
        ..Default::default()
    }
}

/// Rounded, outlined pill (shadcn `Badge variant="outline"`).
pub fn badge(t: Tokens) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(t.muted_foreground),
        border: Border {
            color: t.border,
            width: 1.0,
            radius: 999.0.into(),
        },
        ..Default::default()
    }
}

/// A filled, borderless capsule for the notch's chips (model, context), on `fill`
/// (normally the notch surface).
pub fn chip(t: Tokens, fill: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        text_color: Some(t.muted_foreground),
        background: Some(fill.into()),
        border: Border {
            radius: 999.0.into(),
            ..Border::default()
        },
        ..Default::default()
    }
}

/// [`select`] as a filled capsule, for menus inside the notch.
pub fn chip_select(
    t: Tokens,
    fill: Color,
) -> impl Fn(&Theme, pick_list::Status) -> pick_list::Style {
    move |_, status| pick_list::Style {
        text_color: t.muted_foreground,
        placeholder_color: t.muted_foreground,
        handle_color: t.muted_foreground,
        background: Background::Color(if matches!(status, pick_list::Status::Hovered) {
            mix(fill, t.foreground, 0.06)
        } else {
            fill
        }),
        border: Border {
            radius: 999.0.into(),
            ..Border::default()
        },
    }
}

/// Filled chat bubble for the user's own messages.
pub fn bubble(t: Tokens) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(t.secondary.into()),
        text_color: Some(t.foreground),
        border: Border {
            radius: 18.0.into(),
            ..Border::default()
        },
        ..Default::default()
    }
}

pub fn separator(t: Tokens) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(t.border.into()),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bloop::config::Accent;

    /// Iced matches the family in the font file itself, not the "Segoe UI Variable Text"
    /// alias Windows shows, and an unknown name falls back without a word.
    #[cfg(windows)]
    #[test]
    fn the_interface_font_is_one_windows_11_has() {
        if !std::path::Path::new(r"C:\Windows\Fonts\SegUIVar.ttf").exists() {
            return; // Windows 10 falls back to Segoe UI.
        }
        use iced::advanced::graphics::text::cosmic_text::{
            Attrs, Buffer, Family as Name, Metrics, Shaping, Weight as Thickness,
        };
        load_weights();
        load_weights(); // Again adds nothing.
        // Shape real words: a family can be installed and still lose to a fallback.
        // The lock is let go before any assert, so a failure can't poison other tests.
        let used: Vec<(u16, String)> = {
            let mut fonts = iced::advanced::graphics::text::font_system()
                .write()
                .unwrap();
            let fonts = fonts.raw();
            let mut used = Vec::new();
            for (font, weight) in [(REGULAR, 400), (MEDIUM, 600), (REGULAR, 700)] {
                let Family::Name(wanted) = font.family else {
                    panic!("a named family");
                };
                let attrs = Attrs::new()
                    .family(Name::Name(wanted))
                    .weight(Thickness(weight));
                let mut buffer = Buffer::new(fonts, Metrics::new(14.0, 18.0));
                buffer.set_text(fonts, "Settings", &attrs, Shaping::Advanced, None);
                buffer.shape_until_scroll(fonts, false);
                let ids: Vec<_> = buffer
                    .layout_runs()
                    .flat_map(|run| run.glyphs.iter().map(|g| g.font_id))
                    .collect();
                assert!(!ids.is_empty());
                for id in ids {
                    let face = fonts.db().face(id).unwrap();
                    used.push((weight, face.families[0].0.clone()));
                }
            }
            let listed = fonts
                .db()
                .faces()
                .filter(|face| face.families[0].0 == "Segoe UI Variable")
                .count();
            assert_eq!(listed, 3, "regular, semibold and bold, once each");
            used
        };
        for (weight, family) in used {
            assert_eq!(family, "Segoe UI Variable", "at weight {weight}");
        }
    }

    #[test]
    fn lerp_ends_are_the_themes() {
        let (dark, light) = (Tokens::new(false), Tokens::new(true));
        assert_eq!(Tokens::lerp(dark, light, 0.0), dark);
        assert_eq!(Tokens::lerp(dark, light, 1.0), light);
        assert_eq!(Tokens::lerp(dark, light, -0.2), dark);
        assert_eq!(Tokens::lerp(dark, light, 1.3), light);
        let mid = Tokens::lerp(dark, light, 0.5);
        assert!(mid.background.r > dark.background.r && mid.background.r < light.background.r);
        assert!(mid.foreground.r < dark.foreground.r && mid.foreground.r > light.foreground.r);
        assert_eq!(blend(Color::BLACK, Color::WHITE, 1.0), Color::WHITE);
        assert_eq!(blend(Color::BLACK, Color::WHITE, 0.0), Color::BLACK);
    }

    #[test]
    fn accent_neutral_is_today() {
        for light in [false, true] {
            assert_eq!(
                Tokens::with_accent(light, Accent::Neutral),
                Tokens::new(light)
            );
        }
    }

    #[test]
    fn accent_sets_primary_and_ring() {
        for light in [false, true] {
            let t = Tokens::with_accent(light, Accent::Indigo);
            assert_eq!(t.primary, hex(0x4f46e5));
            assert_eq!(t.ring, hex(0x4f46e5));
            assert_eq!(t.primary_foreground, hex(0xffffff));
            assert_eq!(t.background, Tokens::new(light).background);
        }
    }
}
