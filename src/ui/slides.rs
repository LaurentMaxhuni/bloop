//! The open notch's home: three slides (Now, Music, Controls) shown when the pill is
//! clicked. The chat is one button away, and opens directly from the shortcut, "Hey bloop",
//! dictation into the prompt, or a click on a peek about a reply.

use super::{Island, Message, SHOULDER, ellipsis::ellipsis, live, live::Notice};
use crate::{
    icons::Icon,
    platform,
    presence::Shape,
    style::{self, MEDIUM, Variant},
};
use bloop::motion::{self, Spring};
use bloop::{companion, weather};
use iced::{
    Alignment, Element, Length, Padding, Task,
    widget::{Space, button, column, container, mouse_area, row, scrollable, text},
};
use std::time::Instant;

/// What the open notch shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Panel {
    Slides,
    #[default]
    Chat,
}

pub const SLIDES: usize = 3;
const NOW: usize = 0;
pub const MUSIC: usize = 1;
/// The slides panel's height; its width is the pill's plus this.
pub const HEIGHT: f32 = 252.0;
pub const EXTRA_WIDTH: f32 = 160.0;
/// The weather symbols' font, for one colour like the notch's other icons. The text engine
/// drops the last row of pixels of a colour emoji, which sliced the bottom off the cloud.
const WEATHER_FONT: iced::Font = iced::Font::with_name("Segoe UI Symbol");

#[derive(Debug, Clone)]
pub enum Action {
    Show(usize),
    /// -1 or +1, wrapping (arrow keys and the mouse wheel).
    Step(i32),
    OpenChat,
    OpenSlides,
    /// The clock's once-a-second tick while the Now slide shows.
    Clock,
    Located(Result<weather::Place, String>),
    Weather(Result<weather::Weather, String>),
    SetWeather(bool),
    SetFahrenheit(bool),
    RefreshLocation,
}

#[derive(Debug)]
pub struct State {
    pub panel: Panel,
    pub slide: usize,
    /// The selected tab's pill, in hundredths of a tab, sliding between tabs.
    pub tab: Spring,
    /// The slide's sideways offset in pixels as a new slide comes in, settling at 0.
    pub shift: Spring,
    /// The last reading and when it arrived.
    pub weather: Option<(weather::Weather, Instant)>,
    pub weather_busy: bool,
    pub weather_error: String,
}

impl Default for State {
    fn default() -> Self {
        Self {
            panel: Panel::default(),
            slide: 0,
            tab: Spring::new(0.0),
            shift: Spring::new(0.0),
            weather: None,
            weather_busy: false,
            weather_error: String::new(),
        }
    }
}

/// Corner radius of the tiles inside the open notch.
pub const TILE_RADIUS: f32 = 18.0;

/// How far a new slide travels in from the side, in pixels.
const SHIFT: f32 = 28.0;
/// Stiffness and damping of the tab pill and the slide change: quick, with a small settle.
const TAB_K: f32 = 420.0;
const TAB_ZETA: f32 = 0.8;

impl State {
    /// Shows `slide`, sliding the tab pill to it and the new slide in from its side.
    /// With `animate` false (reduce motion, or the panel is closed) both jump.
    pub fn go_to(&mut self, slide: usize, animate: bool) {
        let slide = slide.min(SLIDES - 1);
        let from = self.slide;
        self.slide = slide;
        self.tab.target = slide as f32 * 100.0;
        if animate && slide != from {
            self.shift.value = if slide > from { SHIFT } else { -SHIFT };
            self.shift.velocity = 0.0;
            self.shift.target = 0.0;
        } else {
            self.tab.snap();
            self.shift = Spring::new(0.0);
        }
    }

    pub fn moving(&self) -> bool {
        !self.tab.settled() || !self.shift.settled()
    }

    pub fn step(&mut self, dt: f32) {
        self.tab.step(TAB_K, TAB_ZETA, dt);
        self.shift.step(TAB_K, motion::CRITICAL, dt);
    }

    pub fn snap(&mut self) {
        self.tab.snap();
        self.shift.snap();
    }
}

impl Island {
    /// Which panel a click on the pill opens: the hover pill, or a reminder or focus notice,
    /// opens the slides; a reply that is streaming and other notices open the chat.
    pub(super) fn panel_for_click(&self, from_hover: bool) -> Panel {
        if self.request.is_some() {
            return Panel::Chat;
        }
        if from_hover {
            return Panel::Slides;
        }
        match self.presence.message().map(|m| self.notice_for(m)) {
            Some(Notice::Reminder | Notice::Focus) => Panel::Slides,
            _ => Panel::Chat,
        }
    }

    /// Switches the open notch between slides and chat, resizing it.
    pub(super) fn set_panel(&mut self, panel: Panel) -> Task<Message> {
        if self.slides.panel == panel {
            return Task::none();
        }
        self.slides.panel = panel;
        if !self.is_open() {
            return Task::none();
        }
        self.retarget(Shape::Expanded, Instant::now());
        let mut tasks = vec![self.update_region()];
        match panel {
            Panel::Chat => tasks.push(iced::widget::operation::focus("prompt")),
            Panel::Slides => tasks.push(self.refresh_weather()),
        }
        Task::batch(tasks)
    }

    pub(super) fn slides_action(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::Show(slide) => {
                let animate = self.is_open() && !self.reduce_motion();
                self.slides.go_to(slide, animate);
                self.refresh_media();
                return self.refresh_weather();
            }
            Action::Step(step) => {
                let n = SLIDES as i32;
                let slide = (self.slides.slide as i32 + step).rem_euclid(n) as usize;
                let animate = self.is_open() && !self.reduce_motion();
                self.slides.go_to(slide, animate);
                self.refresh_media();
                return self.refresh_weather();
            }
            Action::OpenChat => return self.set_panel(Panel::Chat),
            Action::OpenSlides => return self.set_panel(Panel::Slides),
            Action::Clock => {}
            Action::Located(result) => {
                self.slides.weather_busy = false;
                match result {
                    Ok(place) => {
                        self.slides.weather_error.clear();
                        self.slides.weather = None;
                        let save = self.apply_live(move |c| c.weather_place = Some(place.clone()));
                        return Task::batch([save, self.refresh_weather()]);
                    }
                    Err(error) => self.slides.weather_error = error,
                }
            }
            Action::Weather(result) => {
                self.slides.weather_busy = false;
                match result {
                    Ok(reading) => {
                        self.slides.weather_error.clear();
                        self.slides.weather = Some((reading, Instant::now()));
                    }
                    Err(error) => self.slides.weather_error = error,
                }
            }
            Action::SetWeather(on) => {
                self.slides.weather = None;
                self.slides.weather_error.clear();
                let save = self.apply_live(move |c| c.weather = on);
                if on && self.config.weather_place.is_none() {
                    return Task::batch([save, self.locate()]);
                }
                // Back on with a saved place: fetch now if the Now slide is showing.
                return Task::batch([save, self.refresh_weather()]);
            }
            Action::SetFahrenheit(on) => {
                return self.apply_live(move |c| c.weather_fahrenheit = on);
            }
            Action::RefreshLocation => return self.locate(),
        }
        Task::none()
    }

    /// Re-reads the track and volume as the Music slide comes up: a volume or mute change
    /// made elsewhere since the last report shows correctly (no polling).
    fn refresh_media(&self) {
        if self.slides.slide == MUSIC
            && let Some(controller) = &self.controller
        {
            controller.media(platform::MediaControl::Refresh);
        }
    }

    /// Asks for the approximate place (weather switched on, or the user asked).
    fn locate(&mut self) -> Task<Message> {
        if !self.config.weather || self.slides.weather_busy {
            return Task::none();
        }
        self.slides.weather_busy = true;
        Task::perform(weather::locate(), |r| Message::Slides(Action::Located(r)))
    }

    /// Fetches the weather if the Now slide is on screen and the reading is missing or
    /// older than [`weather::REFRESH`]. Never runs in the background.
    pub(super) fn refresh_weather(&mut self) -> Task<Message> {
        let showing =
            self.is_open() && self.slides.panel == Panel::Slides && self.slides.slide == NOW;
        let fresh = self
            .slides
            .weather
            .is_some_and(|(_, at)| at.elapsed() < weather::REFRESH);
        if !self.config.weather || !showing || fresh || self.slides.weather_busy {
            return Task::none();
        }
        let Some(place) = self.config.weather_place.clone() else {
            // The first lookup failed or never finished: try it again now that the slide
            // is open (an error shows instead after a failure, so this doesn't loop).
            if self.slides.weather_error.is_empty() {
                return self.locate();
            }
            return Task::none();
        };
        self.slides.weather_busy = true;
        Task::perform(async move { weather::current(&place).await }, |r| {
            Message::Slides(Action::Weather(r))
        })
    }

    /// Whether the clock needs its once-a-second tick.
    pub(super) fn clock_ticking(&self) -> bool {
        self.is_open() && self.slides.panel == Panel::Slides && self.slides.slide == NOW
    }

    /// The slides panel: a header with the dots and buttons, then the current slide.
    pub(super) fn slides_content(&self) -> Element<'_, Message> {
        let t = self.tokens();
        let header = row![
            self.mascot(22.0),
            text("bloop").size(17).font(MEDIUM),
            Space::new().width(Length::Fill),
            self.small_button(
                Icon::MessagesSquare,
                "Chat",
                "Ask bloop",
                Message::Slides(Action::OpenChat)
            ),
            self.small_button(Icon::ChevronUp, "Hide", "Hide", Message::Toggle),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        // Borderless tabs over a pill that slides to the selected one.
        let mut tabs = row![];
        for (index, label) in ["Now", "Music", "Controls"].into_iter().enumerate() {
            // The label brightens as the pill arrives under it.
            let near = 1.0
                - ((self.slides.tab.value / 100.0) - index as f32)
                    .abs()
                    .min(1.0);
            let color = style::mix(t.muted_foreground, t.foreground, near);
            tabs = tabs.push(
                self.glow(
                    button(
                        container(text(label).size(12).font(MEDIUM).color(color))
                            .center_x(Length::Fill),
                    )
                    .padding([6, 8])
                    .width(Length::Fill)
                    .style(style::btn(t, Variant::Bare))
                    .on_press(Message::Slides(Action::Show(index))),
                    999.0,
                ),
            );
        }
        let at = (self.slides.tab.value * 10.0).clamp(0.0, (SLIDES as f32 - 1.0) * 1000.0);
        let before = at.round() as u16;
        let after = ((SLIDES as f32 - 1.0) * 1000.0 - at).round() as u16;
        let pill = row![
            Space::new().width(Length::FillPortion(before.max(1))),
            container(Space::new())
                .width(Length::FillPortion(1000))
                .height(Length::Fill)
                .style(style::tile(self.raised(), 999.0)),
            Space::new().width(Length::FillPortion(after.max(1))),
        ];
        let tabs = container(iced::widget::stack![pill, tabs].height(28))
            .padding(3)
            .style(style::tile(self.surface(), 999.0));
        let slide = match self.slides.slide {
            NOW => self.now_slide(),
            MUSIC => self.music_slide(),
            _ => self.controls_slide(),
        };
        let body: Element<'_, Message> = if self.size_for(Shape::Expanded).height < HEIGHT {
            scrollable(slide)
                .height(Length::Fill)
                .style(style::scroll(t))
                .into()
        } else {
            mouse_area(self.shifted(slide))
                .on_scroll(|delta| {
                    let d = match delta {
                        iced::mouse::ScrollDelta::Lines { x, y } => x + y,
                        iced::mouse::ScrollDelta::Pixels { x, y } => (x + y) / 40.0,
                    };
                    Message::Slides(Action::Step(if d > 0.0 { -1 } else { 1 }))
                })
                .into()
        };
        column![header, tabs, body]
            .spacing(10)
            .padding(Padding {
                top: 12.0,
                bottom: 14.0,
                left: SHOULDER + 16.0,
                right: SHOULDER + 16.0,
            })
            .into()
    }

    /// `slide` offset sideways by the slide change, fading in as it settles.
    fn shifted<'a>(&self, slide: Element<'a, Message>) -> Element<'a, Message> {
        let shift = self.slides.shift.value;
        let veil = iced::Color {
            a: (shift.abs() / SHIFT).clamp(0.0, 1.0) * 0.85,
            ..self.notch_fill()
        };
        let moved = container(slide)
            .height(Length::Fill)
            .width(Length::Fill)
            .padding(Padding {
                left: shift.max(0.0),
                right: (-shift).max(0.0),
                ..Padding::ZERO
            });
        let cover = container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_: &iced::Theme| container::Style {
                background: Some(veil.into()),
                ..Default::default()
            });
        container(iced::widget::stack![moved, cover])
            .height(Length::Fill)
            .clip(true)
            .into()
    }

    fn now_slide(&self) -> Element<'_, Message> {
        let t = self.tokens();
        let (now, offset) = (bloop::model::unix_seconds(), platform::utc_offset_secs());
        let mut left = column![
            text(companion::clock(now, offset)).size(34).font(MEDIUM),
            text(companion::long_date(now, offset))
                .size(13)
                .color(t.muted_foreground),
        ]
        .spacing(2);
        let next = self
            .companion
            .focus_until
            .filter(|&until| until > now)
            .map(|until| format!("Focus until {}", companion::clock(until, offset)))
            .or_else(|| {
                self.companion.data.next_reminder().and_then(|task| {
                    let due = task.due?;
                    Some(format!(
                        "{} · {}",
                        task.text,
                        companion::when(due, now, offset)
                    ))
                })
            });
        if let Some(next) = next {
            left = left.push(Space::new().height(6)).push(
                row![
                    iced::widget::canvas(live::Tile {
                        notice: Notice::Reminder
                    })
                    .width(16)
                    .height(16),
                    text(super::fit_line(&next, 48).into_owned()).size(12),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        let weather: Element<'_, Message> = if !self.config.weather {
            self.pressable(
                button(text("Show the weather").size(12).color(t.muted_foreground)).padding([4, 8]),
                Variant::Ghost,
                style::RADIUS,
            )
            .on_press(Message::Slides(Action::SetWeather(true)))
            .into()
        } else if let Some((reading, _)) = self.slides.weather {
            let (label, symbol) = weather::describe(reading.code, reading.day);
            let city = self
                .config
                .weather_place
                .as_ref()
                .map_or("", |p| p.city.as_str());
            column![
                row![
                    text(symbol).size(28).font(WEATHER_FONT),
                    text(reading.degrees(self.config.weather_fahrenheit))
                        .size(30)
                        .font(MEDIUM),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
                text(label).size(12),
                ellipsis(city).size(12.0).color(t.muted_foreground),
            ]
            .align_x(Alignment::Center)
            .spacing(1)
            .into()
        } else if !self.slides.weather_error.is_empty() {
            column![
                text(super::fit_line(&self.slides.weather_error, 28).into_owned())
                    .size(12)
                    .color(t.muted_foreground),
                self.pressable(
                    button(text("Try again").size(12)).padding([3, 8]),
                    Variant::Ghost,
                    style::RADIUS,
                )
                .on_press(Message::Slides(Action::RefreshLocation)),
            ]
            .align_x(Alignment::Center)
            .into()
        } else {
            text("Checking the weather…")
                .size(12)
                .color(t.muted_foreground)
                .into()
        };
        let surface = self.surface();
        let clock = container(left)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(14)
            .style(style::tile(surface, TILE_RADIUS));
        let weather = container(weather)
            .center(Length::Fill)
            .padding(14)
            .style(style::tile(surface, TILE_RADIUS));
        row![clock, weather].spacing(8).height(Length::Fill).into()
    }

    fn music_slide(&self) -> Element<'_, Message> {
        let t = self.tokens();
        self.music_card().unwrap_or_else(|| {
            container(
                text(
                    "Nothing is playing. Music from Spotify, a browser or any app that shows in \
                      Windows' media overlay appears here.",
                )
                .size(12)
                .color(t.muted_foreground),
            )
            .width(Length::Fill)
            .padding(14)
            .style(style::tile(self.surface(), TILE_RADIUS))
            .into()
        })
    }

    fn controls_slide(&self) -> Element<'_, Message> {
        let mut t = self.tokens();
        t.secondary = self.surface();
        let tile_at =
            |icon: Icon, label: String, on: bool, message: Message, scale: Option<f32>| {
                let glyph: Element<'_, Message> = if self.icons_ready {
                    super::icon_glyph(icon, 18.0, scale)
                } else {
                    Space::new().height(18).into()
                };
                let tile = button(
                    column![glyph, text(label).size(11).wrapping(text::Wrapping::None)]
                        .spacing(6)
                        .align_x(Alignment::Center)
                        .width(Length::Fill),
                )
                .padding([12, 4])
                .width(Length::Fill)
                .style(style::btn_calm(
                    t,
                    if on {
                        Variant::Primary
                    } else {
                        Variant::Secondary
                    },
                    TILE_RADIUS,
                ))
                .on_press(message);
                self.glow(tile, TILE_RADIUS)
            };
        let tile = |icon: Icon, label: String, on: bool, message: Message| {
            tile_at(icon, label, on, message, None)
        };
        let focusing = self
            .companion
            .focus_until
            .is_some_and(|until| until > bloop::model::unix_seconds());
        let focus = if focusing {
            tile(
                Icon::Square,
                "Stop focus".into(),
                true,
                Message::Companion(super::companion::Action::StopFocus),
            )
        } else {
            tile(
                Icon::Star,
                "Focus 25m".into(),
                false,
                Message::Companion(super::companion::Action::StartFocus(25 * 60)),
            )
        };
        let listening = self.dictation.phase != super::dictation::Phase::Idle;
        let dictate = tile(
            Icon::Mic,
            if listening { "Stop" } else { "Dictate" }.into(),
            listening,
            Message::Dictation(super::dictation::Action::MicButton),
        );
        let wake = tile(
            Icon::Sparkles,
            "Hey bloop".into(),
            self.config.wake_word,
            Message::Wake(super::wake::Action::Toggle(!self.config.wake_word)),
        );
        let (theme_icon, theme_label) = if self.light() {
            (Icon::Moon, "Dark")
        } else {
            (Icon::Sun, "Light")
        };
        // The sun and moon shrink and swap halfway through the crossfade, then grow back.
        let theme = tile_at(
            theme_icon,
            theme_label.into(),
            false,
            Message::Theme,
            Some(self.theme_pop()),
        );
        let settings = tile(
            Icon::SlidersHorizontal,
            "Settings".into(),
            false,
            Message::OpenWindow,
        );
        let chat = tile(
            Icon::MessagesSquare,
            "Chat".into(),
            false,
            Message::Slides(Action::OpenChat),
        );
        column![
            row![focus, dictate, wake].spacing(8),
            row![theme, settings, chat].spacing(8),
        ]
        .spacing(8)
        .into()
    }

    /// The Now slide's weather settings, on the Appearance page.
    pub(super) fn weather_settings(&self) -> Element<'_, Message> {
        let t = self.tokens();
        let mut section = column![
            self.switch(self.config.weather)
                .label("Weather on the notch")
                .on_toggle(|on| Message::Slides(Action::SetWeather(on))),
            text(
                "Shows the weather on the Now slide. bloop asks ipapi.co once for your approximate \
                 location (from your IP address, about city level), then Open-Meteo for the \
                 current weather, at most every 30 minutes and only while the slide is open."
            )
            .size(12)
            .color(t.muted_foreground),
        ]
        .spacing(8);
        if self.config.weather {
            let place =
                self.config
                    .weather_place
                    .as_ref()
                    .map_or("Not found yet".to_owned(), |p| {
                        if p.city.is_empty() {
                            "Found".to_owned()
                        } else {
                            p.city.clone()
                        }
                    });
            section = section
                .push(
                    self.switch(self.config.weather_fahrenheit)
                        .label("Fahrenheit")
                        .on_toggle(|on| Message::Slides(Action::SetFahrenheit(on))),
                )
                .push(
                    row![
                        text(format!("Location: {place}")).size(13),
                        Space::new().width(Length::Fill),
                        self.pressable(
                            button(text("Refresh location").size(12)).padding([4, 10]),
                            Variant::Outline,
                            style::RADIUS,
                        )
                        .on_press_maybe(
                            (!self.slides.weather_busy)
                                .then_some(Message::Slides(Action::RefreshLocation))
                        ),
                    ]
                    .align_y(Alignment::Center),
                );
            if !self.slides.weather_error.is_empty() {
                section = section.push(
                    text(self.slides.weather_error.as_str())
                        .size(12)
                        .color(t.destructive),
                );
            }
        }
        section.into()
    }
}
