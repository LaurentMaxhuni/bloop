//! The chat's micro-animations: the send button springing in and out and popping into
//! Stop, a sent bubble rising from the composer, the composer's text lifting away, the
//! reply fading up as it starts, a shake on an error or a stop, and the copy button's
//! check. Plus the typing dots while Bloop waits for the first word.
//!
//! The springs live in the app, not in widgets, so a view rebuild or a chat switch never
//! replays them. Each per-message effect is keyed by chat id and turn index and dropped
//! once it settles, so it plays once. The app steps them on redraw-synced frames only
//! while one moves, and snaps them under reduce motion.

use super::appear::Look;
use bloop::motion::{CRITICAL, Spring};
use iced::{
    Color, Point, Rectangle, Renderer, Size, Theme, Vector, mouse,
    widget::canvas::{self, Frame, Geometry, Path},
};
use std::f32::consts::TAU;

/// Springs run in percent (0 to 100), since `Spring` settles within half a unit.
const FULL: f32 = 100.0;

/// A sent bubble rises this far, from the composer side, and grows from this scale.
pub const BUBBLE_RISE: f32 = 16.0;
const BUBBLE_FROM: f32 = 0.96;
/// The reply rises less: it grows in place as it types out.
pub const REPLY_RISE: f32 = 10.0;
const REPLY_FROM: f32 = 0.98;
/// How far the composer's sent text lifts as it fades.
pub const GHOST_LIFT: f32 = 8.0;

/// Soft, slightly bouncy springs for things arriving.
const APPEAR_K: f32 = 260.0;
const APPEAR_ZETA: f32 = 0.78;
/// The send button pops in with a little overshoot and leaves without one.
const SEND_K: f32 = 420.0;
const SEND_ZETA: f32 = 0.6;
/// Icon swaps (arrow and Stop, copy and check).
const POP_K: f32 = 480.0;
const POP_ZETA: f32 = 0.62;
/// The composer's sent text is gone quickly.
const GHOST_K: f32 = 500.0;
/// A shake: a stiff, lightly damped spring kicked sideways from rest, about 6 px peak.
const SHAKE_K: f32 = 1600.0;
const SHAKE_ZETA: f32 = 0.2;
const SHAKE_KICK: f32 = 300.0;

/// One effect on one message.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Play {
    pub chat: i64,
    pub index: usize,
    pub spring: Spring,
}

impl Play {
    fn rise(chat: i64, index: usize) -> Self {
        Self {
            chat,
            index,
            spring: Spring {
                value: 0.0,
                velocity: 0.0,
                target: FULL,
            },
        }
    }

    fn of(play: Option<&Play>, chat: i64, index: usize) -> Option<&Play> {
        play.filter(|p| p.chat == chat && p.index == index)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatMotion {
    /// The send button's presence: 0 hidden, 100 shown.
    pub send: Spring,
    /// The send button's icon pop after it swaps between the arrow and Stop.
    pub pop: Spring,
    stop: bool,
    /// The copy button's icon pop after it swaps between copy and check, and the text
    /// that button copies (only its button pops).
    pub copy: Spring,
    copy_of: Option<String>,
    pub bubble: Option<Play>,
    pub reply: Option<Play>,
    /// Sideways offset in pixels, kicked from rest.
    pub shake: Option<Play>,
    /// The text just sent, lifting out of the composer.
    pub ghost: Option<(String, Spring)>,
}

impl Default for ChatMotion {
    fn default() -> Self {
        Self {
            send: Spring::new(0.0),
            pop: Spring::new(FULL),
            stop: false,
            copy: Spring::new(FULL),
            copy_of: None,
            bubble: None,
            reply: None,
            shake: None,
            ghost: None,
        }
    }
}

impl ChatMotion {
    /// The send button should be `shown`, showing Stop when `stop`.
    pub fn set_send(&mut self, shown: bool, stop: bool) {
        self.send.target = if shown { FULL } else { 0.0 };
        if stop != self.stop {
            self.stop = stop;
            self.pop = Spring {
                value: 0.0,
                velocity: 0.0,
                target: FULL,
            };
        }
    }

    /// A message was sent as turn `index`; `typed` is what left the composer.
    pub fn sent(&mut self, chat: i64, index: usize, typed: String) {
        self.bubble = Some(Play::rise(chat, index));
        self.reply = None;
        self.shake = None;
        let lift = Spring {
            value: 0.0,
            velocity: 0.0,
            target: FULL,
        };
        self.ghost = (!typed.trim().is_empty()).then_some((typed, lift));
    }

    /// The reply of turn `index` showed its first text.
    pub fn reply_started(&mut self, chat: i64, index: usize) {
        if Play::of(self.reply.as_ref(), chat, index).is_none() {
            self.reply = Some(Play::rise(chat, index));
        }
    }

    /// Turn `index`'s reply failed or was stopped.
    pub fn shake(&mut self, chat: i64, index: usize) {
        self.shake = Some(Play {
            chat,
            index,
            spring: Spring {
                value: 0.0,
                velocity: SHAKE_KICK,
                target: 0.0,
            },
        });
    }

    /// The button copying `text` swapped its icon.
    pub fn copy_swapped(&mut self, text: &str) {
        if self.copy_of.as_deref() != Some(text) {
            self.copy_of = Some(text.to_owned());
        }
        self.copy = Spring {
            value: 0.0,
            velocity: 0.0,
            target: FULL,
        };
    }

    /// Another chat is showing: no effect carries over.
    pub fn forget(&mut self) {
        self.bubble = None;
        self.reply = None;
        self.shake = None;
        self.ghost = None;
    }

    pub fn moving(&self) -> bool {
        !self.send.settled()
            || !self.pop.settled()
            || !self.copy.settled()
            || self.bubble.is_some()
            || self.reply.is_some()
            || self.shake.is_some()
            || self.ghost.is_some()
    }

    pub fn step(&mut self, dt: f32) {
        let zeta = if self.send.target > self.send.value {
            SEND_ZETA
        } else {
            CRITICAL
        };
        self.send.step(SEND_K, zeta, dt);
        self.pop.step(POP_K, POP_ZETA, dt);
        self.copy.step(POP_K, POP_ZETA, dt);
        if self.copy.settled() {
            self.copy_of = None;
        }
        for (play, k, zeta) in [
            (&mut self.bubble, APPEAR_K, APPEAR_ZETA),
            (&mut self.reply, APPEAR_K, APPEAR_ZETA),
            (&mut self.shake, SHAKE_K, SHAKE_ZETA),
        ] {
            if let Some(p) = play {
                p.spring.step(k, zeta, dt);
                if p.spring.settled() && p.spring.value == p.spring.target {
                    *play = None;
                }
            }
        }
        if let Some((_, spring)) = &mut self.ghost {
            spring.step(GHOST_K, CRITICAL, dt);
            if spring.settled() {
                self.ghost = None;
            }
        }
    }

    /// Jumps every effect to its end (reduce motion).
    pub fn snap(&mut self) {
        self.send.snap();
        self.pop.snap();
        self.copy.snap();
        self.copy_of = None;
        self.forget();
    }

    /// The send button: scaled by its presence and its icon pop.
    pub fn send_look(&self) -> Look {
        let shown = (self.send.value / FULL).max(0.0);
        let pop = self.pop.value / FULL;
        Look {
            offset: Vector::ZERO,
            scale: shown * (0.7 + 0.3 * pop),
            alpha: shown.min(1.0) * (0.4 + 0.6 * pop.clamp(0.0, 1.0)),
        }
    }

    /// The copy button for `text`.
    pub fn copy_look(&self, text: &str) -> Look {
        if self.copy_of.as_deref() != Some(text) {
            return Look::REST;
        }
        let pop = self.copy.value / FULL;
        Look {
            offset: Vector::ZERO,
            scale: 0.7 + 0.3 * pop,
            alpha: pop.clamp(0.0, 1.0),
        }
    }

    /// Turn `index`'s bubble in chat `chat`.
    pub fn bubble_look(&self, chat: i64, index: usize) -> Look {
        Play::of(self.bubble.as_ref(), chat, index).map_or(Look::REST, |p| {
            rise(p.spring.value / FULL, BUBBLE_RISE, BUBBLE_FROM)
        })
    }

    pub fn reply_look(&self, chat: i64, index: usize) -> Look {
        Play::of(self.reply.as_ref(), chat, index).map_or(Look::REST, |p| {
            rise(p.spring.value / FULL, REPLY_RISE, REPLY_FROM)
        })
    }

    pub fn shake_look(&self, chat: i64, index: usize) -> Look {
        Play::of(self.shake.as_ref(), chat, index).map_or(Look::REST, |p| Look {
            offset: Vector::new(p.spring.value, 0.0),
            ..Look::REST
        })
    }

    /// The sent text lifting out of the composer, while it does.
    pub fn ghost(&self) -> Option<(&str, Look)> {
        self.ghost.as_ref().map(|(typed, spring)| {
            let gone = (spring.value / FULL).clamp(0.0, 1.0);
            (
                typed.as_str(),
                Look {
                    offset: Vector::new(0.0, -GHOST_LIFT * gone),
                    scale: 1.0,
                    alpha: 1.0 - gone,
                },
            )
        })
    }
}

/// Rising from `distance` below, growing from `from`, fading in with `progress`.
fn rise(progress: f32, distance: f32, from: f32) -> Look {
    Look {
        offset: Vector::new(0.0, distance * (1.0 - progress)),
        scale: from + (1.0 - from) * progress.min(1.0),
        alpha: progress.clamp(0.0, 1.0),
    }
}

/// One wave of the typing dots takes this long.
const DOTS_PERIOD: f32 = 1.2;
/// Each dot follows the one before by this share of a wave.
const DOTS_LAG: f32 = 0.16;

/// How high dot `i` is in its wave at `t` seconds: 0 resting, 1 at the top.
pub fn dot_wave(t: f32, i: usize) -> f32 {
    let phase = (t / DOTS_PERIOD - i as f32 * DOTS_LAG).rem_euclid(1.0);
    // A bump in the first half of each wave, rest in the second: one dot at a time.
    if phase < 0.5 {
        (phase * TAU).sin().powi(2)
    } else {
        0.0
    }
}

/// The iOS typing indicator: three dots that lift and brighten in turn.
pub struct Dots {
    /// Seconds into the wave; a fixed value draws them still.
    pub t: f32,
    pub color: Color,
}

/// About one line of reply text tall, so the first word doesn't shift the chat.
pub const DOTS_SIZE: Size = Size::new(30.0, 18.0);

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
        let radius = 3.4;
        let gap = (bounds.width - 6.0 * radius) / 2.0;
        for i in 0..3 {
            let wave = dot_wave(self.t, i);
            let x = radius + i as f32 * (2.0 * radius + gap);
            let y = bounds.height / 2.0 + 1.5 - 3.0 * wave;
            frame.fill(
                &Path::circle(Point::new(x, y), radius),
                Color {
                    a: self.color.a * (0.35 + 0.65 * wave),
                    ..self.color
                },
            );
        }
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Steps 1/60 s frames until nothing moves; returns how many it took.
    fn settle(motion: &mut ChatMotion) -> u32 {
        for frame in 1..=600 {
            motion.step(1.0 / 60.0);
            if !motion.moving() {
                return frame;
            }
        }
        panic!("never settled: {motion:?}");
    }

    #[test]
    fn the_send_button_springs_in_with_a_little_overshoot_and_out_without() {
        let mut motion = ChatMotion::default();
        assert!(!motion.moving());
        motion.set_send(true, false);
        let mut peak: f32 = 0.0;
        for _ in 0..120 {
            motion.step(1.0 / 60.0);
            peak = peak.max(motion.send.value);
        }
        assert!(peak > FULL, "pops past full size: {peak}");
        assert!(!motion.moving());
        assert_eq!(motion.send_look(), Look::REST);

        motion.set_send(false, false);
        let mut low: f32 = FULL;
        for _ in 0..120 {
            motion.step(1.0 / 60.0);
            low = low.min(motion.send.value);
        }
        assert!(low >= 0.0, "no bounce back out: {low}");
        assert!(!motion.moving());
        assert_eq!(motion.send_look().scale, 0.0);
    }

    #[test]
    fn swapping_to_stop_pops_the_icon_and_settles() {
        let mut motion = ChatMotion::default();
        motion.set_send(true, false);
        settle(&mut motion);
        motion.set_send(true, true);
        assert!(motion.moving());
        assert!(motion.send_look().scale < 1.0);
        settle(&mut motion);
        assert_eq!(motion.send_look(), Look::REST);
        // The same state again doesn't pop.
        motion.set_send(true, true);
        assert!(!motion.moving());
    }

    #[test]
    fn a_sent_bubble_rises_fades_and_grows_once() {
        let mut motion = ChatMotion::default();
        motion.sent(7, 2, "hello".into());
        let start = motion.bubble_look(7, 2);
        assert_eq!(start.offset.y, BUBBLE_RISE);
        assert_eq!(start.alpha, 0.0);
        assert!((start.scale - BUBBLE_FROM).abs() < 1e-6);
        // Other turns and other chats are untouched.
        assert_eq!(motion.bubble_look(7, 1), Look::REST);
        assert_eq!(motion.bubble_look(8, 2), Look::REST);
        motion.step(1.0 / 60.0);
        let next = motion.bubble_look(7, 2);
        assert!(next.offset.y < BUBBLE_RISE && next.alpha > 0.0, "{next:?}");
        settle(&mut motion);
        assert_eq!(motion.bubble, None, "dropped once played");
        assert_eq!(motion.bubble_look(7, 2), Look::REST);
    }

    #[test]
    fn the_composer_text_lifts_away() {
        let mut motion = ChatMotion::default();
        motion.sent(1, 0, "hi there".into());
        let (typed, look) = motion.ghost().expect("ghost while clearing");
        assert_eq!(typed, "hi there");
        assert_eq!(look, Look::REST);
        motion.step(1.0 / 60.0);
        let (_, look) = motion.ghost().unwrap();
        assert!(look.offset.y < 0.0 && look.alpha < 1.0);
        settle(&mut motion);
        assert!(motion.ghost().is_none());
        // Nothing typed (Retry): no ghost.
        motion.sent(1, 0, "  ".into());
        assert!(motion.ghost().is_none());
    }

    #[test]
    fn a_reply_starts_once() {
        let mut motion = ChatMotion::default();
        motion.reply_started(3, 0);
        motion.step(1.0 / 60.0);
        let midway = motion.reply_look(3, 0);
        // A second start for the same reply doesn't restart it.
        motion.reply_started(3, 0);
        assert_eq!(motion.reply_look(3, 0), midway);
        settle(&mut motion);
        assert_eq!(motion.reply_look(3, 0), Look::REST);
    }

    #[test]
    fn a_shake_swings_both_ways_and_settles_near_six_pixels() {
        let mut motion = ChatMotion::default();
        motion.shake(1, 0);
        let (mut left, mut right) = (0.0_f32, 0.0_f32);
        for _ in 0..120 {
            motion.step(1.0 / 60.0);
            let x = motion.shake_look(1, 0).offset.x;
            left = left.min(x);
            right = right.max(x);
        }
        assert!(right > 4.0 && right < 9.0, "peak {right}");
        assert!(left < -1.0, "swings back: {left}");
        assert!(!motion.moving());
        assert_eq!(motion.shake_look(1, 0), Look::REST);
    }

    #[test]
    fn copy_swaps_pop_and_settle() {
        let mut motion = ChatMotion::default();
        assert_eq!(motion.copy_look("a"), Look::REST);
        motion.copy_swapped("a");
        assert_eq!(motion.copy_look("a").alpha, 0.0);
        // Only the button that swapped pops.
        assert_eq!(motion.copy_look("b"), Look::REST);
        settle(&mut motion);
        assert_eq!(motion.copy_look("a"), Look::REST);
    }

    #[test]
    fn snap_ends_everything_and_forget_drops_messages() {
        let mut motion = ChatMotion::default();
        motion.set_send(true, true);
        motion.sent(1, 0, "x".into());
        motion.reply_started(1, 0);
        motion.shake(1, 0);
        motion.copy_swapped("x");
        motion.snap();
        assert!(!motion.moving());
        assert_eq!(motion.send_look(), Look::REST);
        motion.sent(1, 1, "y".into());
        motion.forget();
        assert_eq!(motion.bubble_look(1, 1), Look::REST);
    }

    #[test]
    fn dots_wave_one_after_another() {
        // Each dot peaks a lag after the one before.
        let peak = |i: usize| {
            (0..1200)
                .map(|ms| ms as f32 / 1000.0)
                .max_by(|a, b| dot_wave(*a, i).total_cmp(&dot_wave(*b, i)))
                .unwrap()
        };
        let (a, b, c) = (peak(0), peak(1), peak(2));
        assert!(a < b && b < c, "{a} {b} {c}");
        for t in [0.0, 0.3, 0.77, 5.1] {
            for i in 0..3 {
                assert!((0.0..=1.0).contains(&dot_wave(t, i)));
            }
        }
    }
}
