//! Live activities: what the compact notch shows while something is going on, in the
//! spirit of a phone's dynamic island. A small "wing" on each side of the text (a mic orb
//! and voice bars while dictating, an equalizer while music plays, a tinted icon tile for
//! a notification), plus the little dictation bubble that sits by the text cursor.
//!
//! Everything here is drawn on canvases from plain numbers, so the shapes are cheap and
//! the maths is testable without a window.

use iced::{
    Color, Point, Rectangle, Renderer, Size, Theme, mouse,
    widget::canvas::{self, Frame, Geometry, LineCap, Path, Stroke},
};
use std::f32::consts::TAU;

/// The microphone-in-use orange, as on macOS and iOS.
pub const MIC: Color = Color::from_rgb(1.0, 0.624, 0.039);
const GREEN: Color = Color::from_rgb(0.204, 0.78, 0.349);
const BLUE: Color = Color::from_rgb(0.039, 0.518, 1.0);
const RED: Color = Color::from_rgb(1.0, 0.271, 0.227);
const PURPLE: Color = Color::from_rgb(0.749, 0.353, 0.949);

/// What a notification is about; picks its icon tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Notice {
    /// No tile: Bloop himself says it.
    #[default]
    Plain,
    Reminder,
    Done,
    Error,
    Update,
    Listening,
    Focus,
}

impl Notice {
    /// The tile's colour; `None` for a plain message.
    pub fn tint(self) -> Option<Color> {
        match self {
            Notice::Plain => None,
            Notice::Reminder | Notice::Listening => Some(MIC),
            Notice::Done => Some(GREEN),
            Notice::Error => Some(RED),
            Notice::Update => Some(BLUE),
            Notice::Focus => Some(PURPLE),
        }
    }
}

/// How tall a bar is (0–1 of the available height) for a microphone RMS. Speech sits
/// around 0.02–0.15 RMS, so the curve is steep at the bottom and saturates early.
pub fn level_height(rms: f32) -> f32 {
    if !rms.is_finite() {
        return 0.0;
    }
    (rms.max(0.0) * 10.0).sqrt().min(1.0)
}

/// Follows a new reading quickly and lets go slowly, so bars jump with a syllable and
/// sink back smoothly instead of flickering.
pub fn smooth_level(previous: f32, reading: f32) -> f32 {
    let reading = if reading.is_finite() { reading } else { 0.0 };
    if reading >= previous {
        previous + (reading - previous) * 0.6
    } else {
        previous * 0.82 + reading * 0.18
    }
}

/// Bars never shrink below this, so a quiet room still shows a calm line of dots.
const FLOOR: f32 = 0.16;

/// Voice bars: taller in the middle, each wobbling a little out of step, all scaled by
/// how loud the voice is. `t` is seconds; `still` freezes the wobble (reduce motion).
pub fn voice_heights(level: f32, t: f32, n: usize, still: bool) -> Vec<f32> {
    let loud = level_height(level);
    let centre = (n.max(1) - 1) as f32 / 2.0;
    (0..n)
        .map(|i| {
            let from_centre = (i as f32 - centre).abs() / (centre + 1.0);
            let envelope = 1.0 - from_centre * 0.55;
            let wobble = if still {
                1.0
            } else {
                0.62 + 0.38 * ((t * 11.0 + i as f32 * 1.9).sin() * 0.5 + 0.5)
            };
            (FLOOR + (1.0 - FLOOR) * loud * envelope * wobble).clamp(FLOOR, 1.0)
        })
        .collect()
}

/// An equalizer for music: each bar bounces on its own two sines. Paused (or reduce
/// motion) rests every bar at a low, even height.
pub fn eq_heights(t: f32, n: usize, playing: bool) -> Vec<f32> {
    (0..n)
        .map(|i| {
            if !playing {
                return FLOOR + 0.1;
            }
            let i = i as f32;
            let a = (t * (5.1 + i * 0.9) + i * 2.3).sin() * 0.5 + 0.5;
            let b = (t * (8.3 - i * 0.7) + i * 0.7).sin() * 0.5 + 0.5;
            (0.22 + 0.78 * (a * 0.6 + b * 0.4)).clamp(FLOOR, 1.0)
        })
        .collect()
}

/// Rounded vertical bars, centred on the canvas's middle line.
pub struct Bars {
    pub heights: Vec<f32>,
    pub color: Color,
}

impl<Message> canvas::Program<Message> for Bars {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let n = self.heights.len().max(1) as f32;
        // Bars and gaps share the width 3 : 2.
        let step = bounds.width / n;
        let bar = (step * 0.6).max(1.5);
        let middle = bounds.height / 2.0;
        for (i, h) in self.heights.iter().enumerate() {
            let height = (h.clamp(0.0, 1.0) * bounds.height).max(bar);
            let x = i as f32 * step + (step - bar) / 2.0;
            let rect = Path::rounded_rectangle(
                Point::new(x, middle - height / 2.0),
                Size::new(bar, height),
                (bar / 2.0).into(),
            );
            frame.fill(&rect, self.color);
        }
        vec![frame.into_geometry()]
    }
}

/// The dictation orb: an orange disc with a microphone, breathing with a soft halo that
/// swells with the voice.
pub struct Orb {
    pub level: f32,
    /// Seconds, for the breathing; ignored when `still`.
    pub t: f32,
    pub still: bool,
    pub color: Color,
    /// The mic glyph's colour (the notch background reads best).
    pub ink: Color,
}

impl<Message> canvas::Program<Message> for Orb {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let side = bounds.width.min(bounds.height);
        let c = Point::new(bounds.width / 2.0, bounds.height / 2.0);
        let core = side * 0.34;
        let breath = if self.still {
            0.0
        } else {
            (self.t * TAU * 0.9).sin() * 0.5 + 0.5
        };
        let swell = level_height(self.level);
        let halo = (core * (1.12 + 0.18 * breath + 0.3 * swell)).min(side / 2.0);
        frame.fill(
            &Path::circle(c, halo),
            Color {
                a: 0.22 + 0.18 * swell,
                ..self.color
            },
        );
        frame.fill(&Path::circle(c, core), self.color);
        mic_glyph(&mut frame, c, core * 1.15, self.ink);
        vec![frame.into_geometry()]
    }
}

/// A microphone of height `size` centred at `c`: capsule, cradle and stand.
fn mic_glyph(frame: &mut Frame, c: Point, size: f32, ink: Color) {
    let u = size / 10.0;
    let stroke = Stroke::default()
        .with_width((u * 1.1).max(1.0))
        .with_color(ink)
        .with_line_cap(LineCap::Round);
    frame.fill(
        &Path::rounded_rectangle(
            Point::new(c.x - 1.6 * u, c.y - 4.2 * u),
            Size::new(3.2 * u, 5.6 * u),
            (1.6 * u).into(),
        ),
        ink,
    );
    let cradle = Path::new(|b| {
        b.arc(canvas::path::Arc {
            center: Point::new(c.x, c.y - 0.6 * u),
            radius: 3.0 * u,
            start_angle: iced::Radians(0.0),
            end_angle: iced::Radians(std::f32::consts::PI),
        });
    });
    frame.stroke(&cradle, stroke);
    let stand = Path::line(
        Point::new(c.x, c.y + 2.4 * u),
        Point::new(c.x, c.y + 4.2 * u),
    );
    frame.stroke(&stand, stroke);
}

/// Three dots rising one after another: "working on it" (transcribing).
pub struct Dots {
    pub t: f32,
    pub still: bool,
    pub color: Color,
}

impl<Message> canvas::Program<Message> for Dots {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let r = (bounds.height * 0.14).min(bounds.width / 9.0);
        let gap = bounds.width / 3.0;
        for i in 0..3 {
            let phase = if self.still {
                0.0
            } else {
                ((self.t * TAU * 1.4) - i as f32 * 0.9).sin().max(0.0)
            };
            let c = Point::new(
                gap * (i as f32 + 0.5),
                bounds.height / 2.0 - phase * bounds.height * 0.22,
            );
            frame.fill(
                &Path::circle(c, r),
                Color {
                    a: 0.45 + 0.55 * phase,
                    ..self.color
                },
            );
        }
        vec![frame.into_geometry()]
    }
}

/// A notification's icon tile: a rounded square washed in the notice's colour, with a
/// simple glyph drawn in it.
pub struct Tile {
    pub notice: Notice,
}

impl<Message> canvas::Program<Message> for Tile {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let Some(tint) = self.notice.tint() else {
            return vec![frame.into_geometry()];
        };
        let side = bounds.width.min(bounds.height);
        let origin = Point::new((bounds.width - side) / 2.0, (bounds.height - side) / 2.0);
        frame.fill(
            &Path::rounded_rectangle(origin, Size::new(side, side), (side * 0.3).into()),
            Color { a: 0.2, ..tint },
        );
        let c = Point::new(origin.x + side / 2.0, origin.y + side / 2.0);
        let u = side / 20.0;
        let stroke = Stroke::default()
            .with_width((1.8 * u).max(1.2))
            .with_color(tint)
            .with_line_cap(LineCap::Round);
        let at = |x: f32, y: f32| Point::new(c.x + x * u, c.y + y * u);
        match self.notice {
            Notice::Plain => {}
            Notice::Reminder => {
                // A bell: dome, rim and clapper.
                let bell = Path::new(|b| {
                    b.move_to(at(-5.5, 3.5));
                    b.line_to(at(-4.5, 2.0));
                    b.line_to(at(-4.5, -1.5));
                    b.bezier_curve_to(at(-4.5, -6.5), at(4.5, -6.5), at(4.5, -1.5));
                    b.line_to(at(4.5, 2.0));
                    b.line_to(at(5.5, 3.5));
                    b.close();
                });
                frame.fill(&bell, tint);
                frame.fill(&Path::circle(at(0.0, 5.3), 1.5 * u), tint);
            }
            Notice::Done => {
                let check = Path::new(|b| {
                    b.move_to(at(-5.0, 0.3));
                    b.line_to(at(-1.5, 3.8));
                    b.line_to(at(5.0, -3.5));
                });
                frame.stroke(&check, stroke.with_width((2.4 * u).max(1.5)));
            }
            Notice::Error => {
                frame.stroke(
                    &Path::line(at(0.0, -5.0), at(0.0, 1.5)),
                    stroke.with_width((2.6 * u).max(1.5)),
                );
                frame.fill(&Path::circle(at(0.0, 5.0), 1.5 * u), tint);
            }
            Notice::Update => {
                frame.stroke(&Path::line(at(0.0, -5.5), at(0.0, 3.0)), stroke);
                let head = Path::new(|b| {
                    b.move_to(at(-4.0, -0.5));
                    b.line_to(at(0.0, 3.5));
                    b.line_to(at(4.0, -0.5));
                });
                frame.stroke(&head, stroke);
                frame.stroke(&Path::line(at(-5.5, 6.0), at(5.5, 6.0)), stroke);
            }
            Notice::Listening => mic_glyph(&mut frame, c, side * 0.62, tint),
            Notice::Focus => {
                // A clock face.
                frame.stroke(&Path::circle(c, 6.2 * u), stroke);
                let hands = Path::new(|b| {
                    b.move_to(at(0.0, -3.6));
                    b.line_to(at(0.0, 0.0));
                    b.line_to(at(2.8, 1.8));
                });
                frame.stroke(&hands, stroke);
            }
        }
        vec![frame.into_geometry()]
    }
}

/// The outline of a pill of `size`, as a polygon for a window region (logical units).
pub fn pill_outline(size: Size) -> Vec<(f32, f32)> {
    let r = size.height.min(size.width) / 2.0;
    let steps = 12;
    let mut points = Vec::with_capacity(2 * (steps + 1));
    // Right cap, top to bottom, then the left cap, bottom to top.
    for i in 0..=steps {
        let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / steps as f32;
        points.push((size.width - r + r * a.cos(), r + r * a.sin()));
    }
    for i in 0..=steps {
        let a = std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / steps as f32;
        points.push((r + r * a.cos(), r + r * a.sin()));
    }
    points
}

// --- The notch's side of it -------------------------------------------------------------

use super::{Island, Message, PILL_CHAR, PILL_TEXT, SHOULDER, UpdateState, fit_line};
use crate::presence::{Event, Shape};
use iced::{
    Alignment, Element, Length, Padding, Task,
    widget::{canvas as draw, container, row, text},
};

/// Tagged messages kept so the pill can find a message's notice; a peek can wait behind
/// another one, so a few are remembered.
const REMEMBERED: usize = 6;

/// The dictation bubble's size (logical pixels).
pub const BUBBLE: Size = Size::new(92.0, 34.0);

impl Island {
    /// Shows `message` as a notification with `notice`'s icon tile.
    pub(super) fn notify(&mut self, notice: Notice, message: String) -> Task<Message> {
        self.tag(notice, &message);
        self.present(Event::Peek(message))
    }

    /// Keeps `message` out (see `Event::Pin`) with `notice`'s icon tile.
    pub(super) fn pin_notice(&mut self, notice: Notice, message: String) -> Task<Message> {
        self.tag(notice, &message);
        self.present(Event::Pin(Some(message)))
    }

    fn tag(&mut self, notice: Notice, message: &str) {
        self.notices.retain(|(m, _)| m != message);
        self.notices.push((message.to_owned(), notice));
        if self.notices.len() > REMEMBERED {
            self.notices.remove(0);
        }
    }

    /// The notice of the message on the pill (the presence's own "All done" is a Done).
    pub(super) fn notice_for(&self, message: &str) -> Notice {
        if message == "All done" {
            return Notice::Done;
        }
        self.notices
            .iter()
            .rev()
            .find(|(m, _)| m == message)
            .map_or(Notice::Plain, |(_, n)| *n)
    }

    fn seconds(&self) -> f32 {
        self.now.saturating_duration_since(self.born).as_secs_f32()
    }

    pub(super) fn playing(&self) -> bool {
        self.now_playing.track.as_ref().is_some_and(|t| t.playing)
    }

    /// Whether a live activity needs animation frames: the dictation pill or bubble, or the
    /// equalizer on a visible pill. Never for the sliver.
    pub(super) fn live_animating(&self) -> bool {
        use super::dictation::Phase;
        if self.reduce_motion() {
            // The voice still moves the bars while dictating, just without the wobble.
            return self.dictation.phase == Phase::Listening;
        }
        if self.dictation.phase != Phase::Idle {
            return true;
        }
        // Only the pill's equalizer moves here: animating the open panel would rebuild the
        // whole chat 30 times a second, so the chat's media card stays still. The Music
        // slide's equalizers animate themselves (`media::LiveBars` asks for redraws, not
        // view rebuilds), gated by `music_eq_live`.
        self.presence.shape() == Shape::Compact
            && self.presence.message().is_none()
            && self.playing()
    }

    /// Reads the microphone on an animation tick.
    pub(super) fn sample_level(&mut self) {
        let d = &mut self.dictation;
        d.smoothed = if d.phase == super::dictation::Phase::Listening {
            smooth_level(d.smoothed, d.level.get())
        } else {
            0.0
        };
    }

    /// The compact notch while something is live, or `None` for the usual mascot pill.
    /// Laid out like an island: a wing on the left, the words, a wing on the right.
    pub(super) fn live_pill(&self) -> Option<Element<'_, Message>> {
        use super::dictation::Phase;
        let t = self.tokens();
        let still = self.reduce_motion();
        let width = self.size_for(Shape::Compact).width;
        let words = |line: &str, wings: f32| {
            // Wings plus the pill's padding, the gaps and the shoulders.
            let room = SHOULDER * 2.0 + 30.0 + wings;
            let chars = ((width - room).max(0.0) / PILL_CHAR) as usize;
            container(
                text(fit_line(line, chars).into_owned())
                    .size(PILL_TEXT)
                    .color(t.foreground)
                    .wrapping(text::Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true)
        };
        let message = self.presence.message();
        let content: Element<'_, Message> = match self.dictation.phase {
            phase @ (Phase::Starting | Phase::Listening | Phase::Transcribing) => {
                let line = match (phase, message) {
                    (Phase::Starting, _) => "Starting the microphone…",
                    (_, Some(message)) => message,
                    (Phase::Listening, None) => "Listening…",
                    _ => "Transcribing…",
                };
                let orb = draw(Orb {
                    level: self.dictation.smoothed,
                    t: self.seconds(),
                    still,
                    color: MIC,
                    ink: t.background,
                })
                .width(24)
                .height(24);
                let right: Element<'_, Message> = if phase == Phase::Listening {
                    draw(Bars {
                        heights: voice_heights(self.dictation.smoothed, self.seconds(), 7, still),
                        color: MIC,
                    })
                    .width(34)
                    .height(16)
                    .into()
                } else {
                    draw(Dots {
                        t: self.seconds(),
                        still,
                        color: t.muted_foreground,
                    })
                    .width(26)
                    .height(16)
                    .into()
                };
                row![orb, words(line, 58.0), right]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into()
            }
            Phase::Idle => match message {
                Some(message) => {
                    let notice = self.notice_for(message);
                    notice.tint()?;
                    row![
                        draw(Tile { notice }).width(22).height(22),
                        words(message, 22.0),
                    ]
                    .spacing(9)
                    .align_y(Alignment::Center)
                    .into()
                }
                None => {
                    let track = self.now_playing.track.as_ref().filter(|t| t.playing)?;
                    let quiet = self.status.is_empty()
                        && self.storage_warning.is_empty()
                        && self.desktop_warning.is_empty()
                        && !matches!(self.update_state, UpdateState::Ready(..));
                    if !quiet {
                        return None;
                    }
                    let line = if track.artist.is_empty() {
                        track.title.clone()
                    } else {
                        format!("{} · {}", track.title, track.artist)
                    };
                    row![
                        self.mascot(26.0),
                        words(&line, 52.0),
                        draw(Bars {
                            heights: eq_heights(self.seconds(), 4, !still),
                            color: t.primary,
                        })
                        .width(20)
                        .height(14),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                    .into()
                }
            },
        };
        Some(content)
    }

    /// The bubble by the text cursor while dictating into another app.
    pub(super) fn overlay_view(&self) -> Element<'_, Message> {
        use super::dictation::Phase;
        // Always the dark notch look: it floats over any app, light or dark.
        let t = crate::style::Tokens::new(false);
        let still = self.reduce_motion();
        let orb = draw(Orb {
            level: self.dictation.smoothed,
            t: self.seconds(),
            still,
            color: MIC,
            ink: t.background,
        })
        .width(26)
        .height(26);
        let right: Element<'_, Message> = if self.dictation.phase == Phase::Transcribing {
            draw(Dots {
                t: self.seconds(),
                still,
                color: t.foreground,
            })
            .width(30)
            .height(18)
            .into()
        } else {
            draw(Bars {
                heights: voice_heights(self.dictation.smoothed, self.seconds(), 7, still),
                color: t.foreground,
            })
            .width(36)
            .height(18)
            .into()
        };
        container(row![orb, right].spacing(8).align_y(Alignment::Center))
            .padding(Padding {
                left: 4.0,
                right: 12.0,
                ..Padding::ZERO
            })
            .center_y(Length::Fill)
            .width(Length::Fill)
            .style(move |_: &Theme| container::Style {
                background: Some(t.background.into()),
                ..Default::default()
            })
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn louder_voices_draw_taller_bars() {
        assert_eq!(level_height(0.0), 0.0);
        assert!(level_height(0.02) > 0.3, "quiet speech is visible");
        assert_eq!(level_height(0.5), 1.0, "shouting saturates");
        assert_eq!(level_height(f32::NAN), 0.0);
        let quiet: f32 = voice_heights(0.0, 1.0, 7, false).iter().sum();
        let loud: f32 = voice_heights(0.08, 1.0, 7, false).iter().sum();
        assert!(loud > quiet * 2.0, "{loud} vs {quiet}");
        // Silence is a calm row at the floor.
        assert!(
            voice_heights(0.0, 3.0, 5, false)
                .iter()
                .all(|&h| h == FLOOR)
        );
    }

    #[test]
    fn voice_bars_peak_in_the_middle_and_stay_in_range() {
        let still = voice_heights(0.1, 0.0, 7, true);
        assert!(still[3] > still[0] && still[3] > still[6]);
        for t in 0..50 {
            for h in voice_heights(0.3, t as f32 * 0.07, 9, false) {
                assert!((FLOOR..=1.0).contains(&h), "{h}");
            }
        }
    }

    #[test]
    fn smoothing_rises_fast_and_falls_slowly() {
        let up = smooth_level(0.0, 0.1);
        assert!(up >= 0.05, "{up}");
        let down = smooth_level(0.1, 0.0);
        assert!(down > 0.07, "{down}");
        assert_eq!(smooth_level(0.2, f32::NAN), 0.2 * 0.82);
    }

    #[test]
    fn equalizer_moves_while_playing_and_rests_when_paused() {
        let a = eq_heights(0.0, 4, true);
        let b = eq_heights(0.25, 4, true);
        assert_ne!(a, b, "bars move over time");
        assert!(a.iter().chain(&b).all(|h| (FLOOR..=1.0).contains(h)));
        let paused = eq_heights(0.0, 4, false);
        assert_eq!(paused, eq_heights(9.0, 4, false), "paused bars hold still");
    }

    #[test]
    fn pill_outline_stays_inside_its_size() {
        let size = Size::new(96.0, 34.0);
        let points = pill_outline(size);
        assert!(points.len() > 20);
        for (x, y) in points {
            assert!((-0.01..=96.01).contains(&x) && (-0.01..=34.01).contains(&y));
        }
    }

    #[test]
    fn only_plain_notices_have_no_tile() {
        assert!(Notice::Plain.tint().is_none());
        for notice in [
            Notice::Reminder,
            Notice::Done,
            Notice::Error,
            Notice::Update,
            Notice::Listening,
            Notice::Focus,
        ] {
            assert!(notice.tint().is_some(), "{notice:?}");
        }
    }
}
