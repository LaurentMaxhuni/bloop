//! The notch's audio controls: what's playing (any app that reports to Windows' media
//! overlay: Spotify, browsers, …) with its album art and position, previous / play-pause /
//! next, and the speakers' volume. Updates arrive as platform events; nothing here polls.
//!
//! Motion: the play / pause glyphs cross-fade and scale into each other, skipping nudges
//! the title 10 px in the skip's direction and springs it back, and the mute glyph
//! cross-fades. These springs step on the notch's redraw-synced frames only while they
//! move, and snap under reduce motion or while the notch is closed.

use super::{
    Island, Message,
    ellipsis::ellipsis,
    live::{Bars, eq_heights},
};
use crate::{
    icons::{self, Icon},
    platform::{MediaControl, NowPlaying, Timeline},
    style::{self, MEDIUM, Variant},
};
use bloop::motion::Spring;
use iced::{
    Alignment, Color, Element, Length, Rectangle, Renderer, Task, Theme, mouse,
    widget::{button, canvas, column, container, image, progress_bar, row, slider, stack, text},
    window,
};
use std::time::{Duration, Instant};

/// The glyph cross-fades run from 0 to this (springs settle within half a unit).
const FULL: f32 = 100.0;
/// Stiffness and damping of the glyph cross-fades: quick, with a hint of overshoot.
const MORPH_K: f32 = 420.0;
const MORPH_ZETA: f32 = 0.75;
/// The skip nudge: a kick of this many px/s into a lively spring peaks near 10 px.
const NUDGE_K: f32 = 400.0;
const NUDGE_ZETA: f32 = 0.6;
const NUDGE_KICK: f32 = 400.0;
/// A position report older than this is treated as fresh (a wrong clock, not a real age).
const MAX_REPORT_AGE: Duration = Duration::from_secs(6 * 60 * 60);
/// Width of the small equalizer after a playing title, and the gap before it.
const TITLE_BARS: f32 = 11.0;
const TITLE_GAP: f32 = 6.0;
/// How often the Music slide's position moves on while playing.
pub const PROGRESS_TICK: Duration = Duration::from_secs(1);
/// The live equalizer's frame interval (about 30 fps).
const EQ_FRAME: Duration = Duration::from_millis(33);
/// A seek that hasn't moved for this long is sent without waiting for a release.
const SEEK_SETTLE: Duration = Duration::from_millis(500);

/// The Music UI's own animation and seek state.
#[derive(Debug)]
pub struct Fx {
    /// 0 shows the play glyph, [`FULL`] the pause glyph.
    pub play: Spring,
    /// 0 shows the speaker, [`FULL`] the muted speaker.
    pub mute: Spring,
    /// The title's sideways offset in px after a skip, springing back to 0.
    pub nudge: Spring,
    /// The decoded art, keyed by the platform's art id, so it uploads once per picture.
    art: Option<(u64, image::Handle)>,
    /// When the timeline's reported position was true, on this machine's clock.
    pub anchor: Instant,
    /// The position under the pointer while the progress bar is dragged.
    pub seeking: Option<f32>,
    /// Counts seek moves, so only the newest one's timer settles the seek.
    pub seek_generation: u64,
}

impl Default for Fx {
    fn default() -> Self {
        Self {
            play: Spring::new(0.0),
            mute: Spring::new(0.0),
            nudge: Spring::new(0.0),
            art: None,
            anchor: Instant::now(),
            seeking: None,
            seek_generation: 0,
        }
    }
}

impl Fx {
    pub fn moving(&self) -> bool {
        !self.play.settled() || !self.mute.settled() || !self.nudge.settled()
    }

    pub fn step(&mut self, dt: f32) {
        self.play.step(MORPH_K, MORPH_ZETA, dt);
        self.mute.step(MORPH_K, MORPH_ZETA, dt);
        self.nudge.step(NUDGE_K, NUDGE_ZETA, dt);
    }

    pub fn snap(&mut self) {
        self.play.snap();
        self.mute.snap();
        self.nudge.snap();
    }

    /// Kicks the title toward `direction` (+1 next, -1 previous); it springs back.
    pub fn kick(&mut self, direction: f32) {
        self.nudge.target = 0.0;
        self.nudge.velocity = direction.signum() * NUDGE_KICK;
    }
}

/// Seek drags and the position's once-a-second tick.
#[derive(Debug, Clone, Copy)]
pub enum Action {
    /// The progress bar is being dragged to this many seconds.
    Drag(f32),
    /// The drag ended: seek there.
    Release,
    /// The bar hasn't moved since this [`Fx::seek_generation`]: seek there. Iced's slider
    /// reports no release for the arrow keys or Ctrl + wheel, nor if it goes mid-drag.
    Settle(u64),
    /// The Music slide's position moves on (only while it shows and music plays).
    Tick,
}

/// Where the track is `since` seconds after `timeline` was true: moved on at its rate
/// while playing, held while paused, never past either end.
pub fn elapsed(timeline: &Timeline, playing: bool, since: f32) -> f32 {
    let moved = if playing {
        since.max(0.0) * timeline.rate
    } else {
        0.0
    };
    (timeline.position + moved).clamp(0.0, timeline.duration)
}

/// The local instant at which a position reported at `reported_ms` (Unix milliseconds)
/// was true, given that it is `now_ms` at `now`. Unknown or implausible ages count as 0.
pub fn anchor_for(reported_ms: i64, now_ms: i64, now: Instant) -> Instant {
    if reported_ms <= 0 {
        return now;
    }
    let age = Duration::from_millis(u64::try_from(now_ms - reported_ms).unwrap_or(0));
    if age > MAX_REPORT_AGE {
        return now;
    }
    now.checked_sub(age).unwrap_or(now)
}

/// `m:ss`, or `h:mm:ss` from an hour.
pub fn clock(seconds: f32) -> String {
    let total = seconds.max(0.0) as u64;
    let (h, m, s) = (total / 3600, (total / 60) % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// A small equalizer that animates itself: while `animate`, it asks for a redraw every
/// [`EQ_FRAME`] and moves on its own clock, so the view is never rebuilt for it.
pub struct LiveBars {
    pub bars: usize,
    pub color: Color,
    pub animate: bool,
}

#[derive(Debug, Default)]
pub struct LiveClock {
    start: Option<Instant>,
    t: f32,
}

impl<Message> canvas::Program<Message> for LiveBars {
    type State = LiveClock;

    fn update(
        &self,
        state: &mut LiveClock,
        event: &canvas::Event,
        _bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        let canvas::Event::Window(window::Event::RedrawRequested(now)) = event else {
            return None;
        };
        if !self.animate {
            state.start = None;
            return None;
        }
        let start = *state.start.get_or_insert(*now);
        state.t = now.saturating_duration_since(start).as_secs_f32();
        Some(canvas::Action::request_redraw_at(*now + EQ_FRAME))
    }

    fn draw(
        &self,
        state: &LiveClock,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let bars = Bars {
            heights: eq_heights(state.t, self.bars, self.animate),
            color: self.color,
        };
        <Bars as canvas::Program<Message>>::draw(&bars, &(), renderer, theme, bounds, cursor)
    }
}

/// How the Music slide and the chat's media card differ.
#[derive(Clone, Copy)]
struct Layout {
    art: f32,
    art_radius: f32,
    title: f32,
    play: f32,
    skip: f32,
    /// Elapsed and remaining times beside the progress bar.
    times: bool,
}

const SLIDE: Layout = Layout {
    art: 56.0,
    art_radius: 14.0,
    title: 15.0,
    play: 24.0,
    skip: 17.0,
    times: true,
};

const COMPACT: Layout = Layout {
    art: 40.0,
    art_radius: 10.0,
    title: 14.0,
    play: 20.0,
    skip: 15.0,
    times: false,
};

impl Island {
    pub(super) fn media_control(&mut self, control: MediaControl) -> Task<Message> {
        let animate = self.music_animates();
        // Move the slider and mute icon at once; the platform's report follows.
        match control {
            MediaControl::SetVolume(level) => {
                if let Some((volume, _)) = &mut self.now_playing.volume {
                    *volume = level;
                }
            }
            MediaControl::ToggleMute => {
                if let Some((_, muted)) = &mut self.now_playing.volume {
                    *muted = !*muted;
                    self.music.mute.target = if *muted { FULL } else { 0.0 };
                    if !animate {
                        self.music.mute.snap();
                    }
                }
            }
            MediaControl::Next | MediaControl::Previous if animate => {
                self.music.kick(if control == MediaControl::Next {
                    1.0
                } else {
                    -1.0
                });
            }
            _ => {}
        }
        if let Some(controller) = &self.controller {
            controller.media(control);
        }
        Task::none()
    }

    /// Takes a fresh report from Windows: the glyph targets, the art and the position.
    pub(super) fn media_report(&mut self, now: NowPlaying) {
        let animate = self.music_animates();
        let playing = now.track.as_ref().is_some_and(|t| t.playing);
        let muted = now.volume.is_some_and(|(_, m)| m);
        self.music.play.target = if playing { FULL } else { 0.0 };
        self.music.mute.target = if muted { FULL } else { 0.0 };
        if !animate {
            self.music.play.snap();
            self.music.mute.snap();
        }
        let art = now.track.as_ref().and_then(|t| t.art.as_ref());
        match art {
            Some(art) if self.music.art.as_ref().map(|(id, _)| *id) != Some(art.id) => {
                let handle =
                    image::Handle::from_rgba(art.width, art.height, art.rgba.as_ref().to_vec());
                self.music.art = Some((art.id, handle));
            }
            Some(_) => {}
            None => self.music.art = None,
        }
        if let Some(timeline) = now.track.as_ref().and_then(|t| t.timeline) {
            self.music.anchor = anchor_for(timeline.reported, unix_ms(), Instant::now());
        }
        // A seek belongs to the track it was started on.
        let same_track = match (&self.now_playing.track, &now.track) {
            (Some(old), Some(new)) => {
                old.title == new.title && old.artist == new.artist && new.timeline.is_some()
            }
            _ => false,
        };
        if !same_track {
            self.music.seeking = None;
        }
        self.now_playing = now;
    }

    pub(super) fn music_action(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::Drag(seconds) => {
                self.music.seeking = Some(seconds);
                self.music.seek_generation += 1;
                let generation = self.music.seek_generation;
                return Task::perform(async { tokio::time::sleep(SEEK_SETTLE).await }, move |()| {
                    Message::Music(Action::Settle(generation))
                });
            }
            // An older move's timer: the bar has moved since.
            Action::Settle(generation) if generation != self.music.seek_generation => {}
            Action::Release | Action::Settle(_) => {
                let Some(seconds) = self.music.seeking.take() else {
                    return Task::none();
                };
                // Show the new position at once; the app's own report follows.
                if let Some(timeline) = self
                    .now_playing
                    .track
                    .as_mut()
                    .and_then(|t| t.timeline.as_mut())
                {
                    timeline.position = seconds.clamp(0.0, timeline.duration);
                    self.music.anchor = Instant::now();
                }
                return self.media_control(MediaControl::Seek(seconds));
            }
            // The view reads the clock; the tick only asks for it to be drawn again.
            Action::Tick => {}
        }
        Task::none()
    }

    /// The cached art's id and image id, for tests.
    #[cfg(test)]
    pub(super) fn music_art_id(&self) -> Option<(u64, iced::advanced::image::Id)> {
        self.music.art.as_ref().map(|(id, h)| (*id, h.id()))
    }

    /// Whether the Music UI's springs animate: the notch is open and motion is on. Otherwise
    /// they jump, as nothing would show the motion.
    fn music_animates(&self) -> bool {
        self.is_open() && !self.reduce_motion()
    }

    fn music_showing(&self) -> bool {
        self.is_open()
            && self.slides.panel == super::slides::Panel::Slides
            && self.slides.slide == super::slides::MUSIC
    }

    /// Whether the position needs its once-a-second tick: the Music slide shows a playing
    /// track with a length, and the bar isn't being dragged.
    pub(super) fn progress_ticking(&self) -> bool {
        self.music_showing()
            && self.playing()
            && self.music.seeking.is_none()
            && self
                .now_playing
                .track
                .as_ref()
                .is_some_and(|t| t.timeline.is_some())
    }

    /// Whether the Music slide's equalizers move: it shows, music plays, motion is on.
    /// The chat's media card keeps them still (see `live_animating`).
    pub(super) fn music_eq_live(&self) -> bool {
        self.music_showing() && self.playing() && !self.reduce_motion()
    }

    /// The artwork: the album art, rounded, or an equalizer tile.
    fn artwork(&self, layout: Layout, live: bool) -> Element<'_, Message> {
        let t = self.tokens();
        if let Some((_, handle)) = &self.music.art {
            return image(handle.clone())
                .width(layout.art)
                .height(layout.art)
                .content_fit(iced::ContentFit::Cover)
                .border_radius(layout.art_radius)
                .into();
        }
        container(
            canvas(LiveBars {
                bars: 4,
                color: t.primary_foreground,
                animate: live,
            })
            .width(layout.art * 0.5)
            .height(layout.art * 0.43),
        )
        .center(layout.art)
        .style(style::tile(t.primary, layout.art_radius))
        .into()
    }

    /// Two glyphs cross-fading: `mix` 0 shows `from`, 1 shows `to`, each growing in as
    /// it appears.
    fn morph(
        &self,
        from: Icon,
        to: Icon,
        mix: f32,
        size: f32,
        color: Color,
    ) -> Element<'_, Message> {
        let mix = mix.clamp(0.0, 1.0);
        let glyph = |icon: Icon, amount: f32| {
            container(
                text(icon.codepoint().to_string())
                    .font(icons::FONT)
                    .size(size * (0.6 + 0.4 * amount))
                    .color(Color {
                        a: color.a * amount,
                        ..color
                    }),
            )
            .center(size + 4.0)
        };
        stack![glyph(from, 1.0 - mix), glyph(to, mix)].into()
    }

    /// Previous, play / pause and next, each with the animated press.
    fn transport(&self, layout: Layout) -> Element<'_, Message> {
        let t = self.tokens();
        let Some(track) = &self.now_playing.track else {
            return row![].into();
        };
        let button_for = |content: Element<'static, Message>, side: f32, tip, enabled: bool, c| {
            let button = button(container(content).center(side))
                .padding(0)
                .style(style::btn_calm(t, Variant::Ghost, 999.0))
                .on_press_maybe(enabled.then_some(Message::Media(c)));
            self.tip(self.glow(button, 999.0), tip)
        };
        let glyph = |icon: Icon, word: &'static str, size: f32| -> Element<'static, Message> {
            if self.icons_ready {
                text(icon.codepoint().to_string())
                    .font(icons::FONT)
                    .size(size)
                    .into()
            } else {
                text(word).size(12).into()
            }
        };
        let play: Element<'_, Message> = if self.icons_ready {
            self.morph(
                Icon::Play,
                Icon::Pause,
                self.music.play.value / FULL,
                layout.play,
                t.foreground,
            )
        } else {
            text(if track.playing { "Pause" } else { "Play" })
                .size(12)
                .into()
        };
        let play_button = button(container(play).center(layout.play + 18.0))
            .padding(0)
            .style(style::btn_calm(t, Variant::Ghost, 999.0))
            .on_press_maybe(
                track
                    .can_toggle
                    .then_some(Message::Media(MediaControl::TogglePlay)),
            );
        row![
            button_for(
                glyph(Icon::SkipBack, "Prev", layout.skip),
                layout.skip + 16.0,
                "Previous",
                track.can_previous,
                MediaControl::Previous,
            ),
            self.tip(
                self.glow(play_button, 999.0),
                if track.playing { "Pause" } else { "Play" }
            ),
            button_for(
                glyph(Icon::SkipForward, "Next", layout.skip),
                layout.skip + 16.0,
                "Next",
                track.can_next,
                MediaControl::Next,
            ),
        ]
        .spacing(2)
        .align_y(Alignment::Center)
        .into()
    }

    /// Artwork, title and artist (with a small equalizer while playing), and the transport.
    /// The gap before the title carries the skip nudge.
    fn track_row(&self, layout: Layout, live: bool) -> Option<Element<'_, Message>> {
        let t = self.tokens();
        let track = self.now_playing.track.as_ref()?;
        // The equalizer and its gap keep their place after a long title.
        let bars = if track.playing {
            TITLE_BARS + TITLE_GAP
        } else {
            0.0
        };
        let mut title = row![
            ellipsis(track.title.as_str())
                .size(layout.title)
                .font(MEDIUM)
                .reserve(bars)
        ]
        .spacing(TITLE_GAP)
        .align_y(Alignment::Center);
        if track.playing {
            title = title.push(
                canvas(LiveBars {
                    bars: 3,
                    color: t.primary,
                    animate: live,
                })
                .width(TITLE_BARS)
                .height(10),
            );
        }
        let words = column![
            container(title).width(Length::Fill).clip(true),
            ellipsis(track.artist.as_str())
                .size(12.0)
                .color(t.muted_foreground),
        ]
        .spacing(2)
        .width(Length::Fill)
        .clip(true);
        let gap = (12.0 + self.music.nudge.value).max(0.0);
        Some(
            row![
                self.artwork(layout, live),
                iced::widget::Space::new().width(gap),
                words,
                iced::widget::Space::new().width(8),
                self.transport(layout),
            ]
            .align_y(Alignment::Center)
            .into(),
        )
    }

    /// A thin rounded progress bar, seekable when the app allows it, with the elapsed and
    /// remaining times in the full layout. `None` without a timeline.
    fn progress_row(&self, layout: Layout) -> Option<Element<'_, Message>> {
        let t = self.tokens();
        let track = self.now_playing.track.as_ref()?;
        let timeline = track.timeline?;
        let since = Instant::now()
            .saturating_duration_since(self.music.anchor)
            .as_secs_f32();
        let at = self
            .music
            .seeking
            .unwrap_or_else(|| elapsed(&timeline, track.playing, since));
        let rail = style::mix(t.muted_foreground, self.notch_fill(), 0.55);
        let bar: Element<'_, Message> = if timeline.can_seek {
            slider(0.0..=timeline.duration, at, |v| {
                Message::Music(Action::Drag(v))
            })
            .on_release(Message::Music(Action::Release))
            .step(0.5_f32)
            .height(12)
            .width(Length::Fill)
            .style(style::slim_slider(t.foreground, rail))
            .into()
        } else {
            progress_bar(0.0..=timeline.duration, at)
                .girth(4)
                .length(Length::Fill)
                .style(move |_: &Theme| progress_bar::Style {
                    background: rail.into(),
                    bar: t.foreground.into(),
                    border: iced::Border {
                        radius: 2.0.into(),
                        ..Default::default()
                    },
                })
                .into()
        };
        if !layout.times {
            return Some(bar);
        }
        let time = |s: String| {
            text(s)
                .size(10)
                .color(t.muted_foreground)
                .width(38)
                .wrapping(text::Wrapping::None)
        };
        Some(
            row![
                time(clock(at)),
                bar,
                time(format!("-{}", clock(timeline.duration - at)))
                    .align_x(iced::alignment::Horizontal::Right),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into(),
        )
    }

    /// The speakers: an animated mute toggle, a slim filled slider and the level.
    fn volume_row(&self) -> Option<Element<'_, Message>> {
        let t = self.tokens();
        let (level, muted) = self.now_playing.volume?;
        let mix = self.music.mute.value / FULL;
        let word = if muted { "Unmute" } else { "Mute" };
        let label: Element<'_, Message> = if self.icons_ready {
            self.morph(Icon::Volume, Icon::VolumeX, mix, 14.0, t.muted_foreground)
        } else {
            text(word).size(12).into()
        };
        let mute = button(container(label).center(26))
            .padding(0)
            .style(style::btn_calm(t, Variant::Ghost, 999.0))
            .on_press(Message::Media(MediaControl::ToggleMute));
        let rail = style::mix(t.muted_foreground, self.notch_fill(), 0.55);
        // Muted, the fill fades toward the rail with the glyph.
        let fill = style::mix(t.foreground, t.muted_foreground, mix.clamp(0.0, 1.0));
        Some(
            row![
                self.tip(self.glow(mute, 999.0), word),
                slider(0.0..=1.0, level, |v| {
                    Message::Media(MediaControl::SetVolume(v))
                })
                .step(0.02_f32)
                .height(12)
                .width(Length::Fill)
                .style(style::slim_slider(fill, rail)),
                text(if muted {
                    "Muted".to_owned()
                } else {
                    format!("{:.0}%", level * 100.0)
                })
                .size(11)
                .color(t.muted_foreground)
                .width(38)
                .align_x(iced::alignment::Horizontal::Right),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .into(),
        )
    }

    /// The pill's line while something plays and bloop has nothing else to say.
    pub(super) fn playing_line(&self) -> Option<String> {
        let track = self.now_playing.track.as_ref().filter(|t| t.playing)?;
        Some(if track.artist.is_empty() {
            format!("♪ {}", track.title)
        } else {
            format!("♪ {} · {}", track.title, track.artist)
        })
    }

    /// Now playing and volume, above the chat, as a compact card: artwork, the track,
    /// transport, a thin progress bar and the volume. Its equalizers stay still: animating
    /// the open chat would redraw it 30 times a second (see `live_animating`).
    /// `None` when Windows reports neither a track nor speakers.
    pub(super) fn media_row(&self) -> Option<Element<'_, Message>> {
        let np = &self.now_playing;
        if np.track.is_none() && np.volume.is_none() {
            return None;
        }
        let card = column![]
            .spacing(8)
            .push(self.track_row(COMPACT, false))
            .push(self.progress_row(COMPACT))
            .push(self.volume_row());
        Some(
            container(card)
                .padding([12, 14])
                .width(Length::Fill)
                .style(style::tile(self.surface(), super::slides::TILE_RADIUS))
                .into(),
        )
    }

    /// The Music slide: artwork and track with the transport, the position, then the
    /// volume. `None` when Windows reports neither a track nor speakers.
    pub(super) fn music_card(&self) -> Option<Element<'_, Message>> {
        let np = &self.now_playing;
        if np.track.is_none() && np.volume.is_none() {
            return None;
        }
        let live = self.music_eq_live();
        let card = column![]
            .spacing(8)
            .push(self.track_row(SLIDE, live))
            .push(self.progress_row(SLIDE))
            .push(self.volume_row());
        Some(
            container(card)
                .padding([12, 14])
                .width(Length::Fill)
                .height(Length::Fill)
                .center_y(Length::Fill)
                .style(style::tile(self.surface(), super::slides::TILE_RADIUS))
                .into(),
        )
    }
}
