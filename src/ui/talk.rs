//! Bloop's voice overlay: after "Hey bloop", a bigger Bloop drops out of the notch with a
//! speech bubble beside him. He listens, repeats what he heard (with a moment to cancel),
//! thinks while the model works, and talks while the reply types out, then reacts and goes
//! away on his own. A click on the bubble opens the chat with the whole reply.
//!
//! The overlay is its own small window, like the dictation bubble: borderless, always on
//! top and never activated, so whatever the user was doing keeps the keyboard.

use super::{Island, Message};
use crate::{
    mascot::{Mascot, Mood},
    platform,
    presence::Event,
    style::Tokens,
};
use bloop::model::MAX_PROMPT;
use iced::{
    Alignment, Background, Border, Element, Length, Size, Task, Theme,
    widget::{Space, button, canvas, column, container, mouse_area, row, scrollable, text},
    window,
};
use std::time::{Duration, Instant};

/// The overlay while listening, repeating a request or saying something short.
pub const SMALL: Size = Size::new(360.0, 104.0);
/// The overlay while a reply is on show.
pub const LARGE: Size = Size::new(480.0, 196.0);
/// Bloop's round badge (diameter); the speech bubble sits to its right.
const BADGE: f32 = 92.0;
/// Room between the badge and the bubble, where the bubble's tail points at Bloop.
const TAIL: f32 = 12.0;
/// Half the height of the tail where it meets the bubble.
const TAIL_HALF: f32 = 9.0;
/// Corner radius of the speech bubble.
const RADIUS: f32 = 18.0;
/// Gap between the bottom of the notch and the overlay.
const GAP: f32 = 8.0;
/// How long a heard request waits before it's sent, so a misheard one can be cancelled.
pub const SEND_AFTER: Duration = Duration::from_millis(1400);
/// How long a short line ("Didn't catch that") stays up.
const SAY_FOR: Duration = Duration::from_millis(2600);

#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    Hidden,
    /// "Hey bloop" alone: waiting for the request.
    Listening,
    /// The request as heard, about to be sent.
    Heard(String),
    /// Sent: thinking until the reply starts, then talking while it types out.
    Replying,
    /// The reply is complete; Bloop reacts and the overlay leaves after a while.
    Done,
    /// A short line with a face (a local command's result, a miss, an error).
    Said(Mood, String),
}

impl Phase {
    fn size(&self) -> Size {
        match self {
            Self::Replying | Self::Done => LARGE,
            _ => SMALL,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Action {
    /// The overlay's window exists; make it a no-activate overlay.
    Opened(window::Id),
    /// The cancel window of a heard request ran out (tagged with the overlay's generation).
    Send(u64),
    /// A timed overlay ran out (tagged with the overlay's generation).
    Dismiss(u64),
    /// The close button: hides the overlay and drops a request that wasn't sent yet.
    Close,
    /// A click on the bubble: open the chat with the whole conversation.
    OpenChat,
}

#[derive(Debug)]
pub struct State {
    pub phase: Phase,
    /// The window, made on first use and then hidden and reused.
    pub window: Option<window::Id>,
    ready: bool,
    /// The size the window was last shown at; `None` while hidden.
    shown: Option<Size>,
    /// Bumped on every phase change, so a stale timer does nothing.
    generation: u64,
    /// The request whose reply is on show.
    request: u64,
    /// The chat and profile a heard request belongs to; it is never sent elsewhere.
    heard_for: (i64, u32),
    /// When the current phase began, for the mascot's one-shot motions.
    since: Instant,
    /// Bloop paused the media when woken; it plays again when he's done.
    pub(super) paused_media: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            phase: Phase::Hidden,
            window: None,
            ready: false,
            shown: None,
            generation: 0,
            request: 0,
            heard_for: (0, 0),
            since: Instant::now(),
            paused_media: false,
        }
    }
}

impl State {
    pub fn visible(&self) -> bool {
        self.phase != Phase::Hidden
    }

    /// The overlay's window was closed (by the system); the next show makes a new one.
    pub fn closed(&mut self, id: window::Id) -> bool {
        if self.window != Some(id) {
            return false;
        }
        self.window = None;
        self.ready = false;
        self.shown = None;
        true
    }
}

fn after(wait: Duration, message: Action) -> Task<Message> {
    Task::perform(async move { tokio::time::sleep(wait).await }, move |()| {
        Message::Talk(message.clone())
    })
}

impl Island {
    #[cfg(test)]
    pub(super) fn talk_generation(&self) -> u64 {
        self.talk.generation
    }

    /// Debug builds: shows the overlay in one phase, for screenshots without a microphone.
    #[cfg(debug_assertions)]
    pub(super) fn debug_talk(&mut self, phase: &str) -> Task<Message> {
        let reply = concat!(
            "Sure! A monad is a way to chain steps that carry some context, like ",
            "\"maybe there's no value\" or \"this can fail\". Each step gets the plain value ",
            "and returns a wrapped one, and bind glues them together."
        );
        let phase = match phase {
            "listening" => Phase::Listening,
            "heard" => Phase::Heard("what's a monad, in one paragraph?".into()),
            "thinking" => Phase::Said(Mood::Thinking, String::new()),
            "reply" => {
                self.turns.push(super::Turn {
                    user: "what's a monad?".into(),
                    assistant: reply.into(),
                    complete: true,
                });
                self.talk.request = self.request_id;
                Phase::Done
            }
            _ => Phase::Said(Mood::Oops, "Sorry, I didn't catch that.".into()),
        };
        self.talk.phase = phase;
        self.sync_talk()
    }

    /// Shows `phase` (or hides the overlay for `Phase::Hidden`).
    pub(super) fn talk(&mut self, phase: Phase) -> Task<Message> {
        let talk = &mut self.talk;
        talk.generation += 1;
        talk.since = Instant::now();
        talk.phase = phase;
        let generation = talk.generation;
        if matches!(talk.phase, Phase::Heard(_)) {
            talk.heard_for = (self.chat.id, self.chat.profile);
        }
        let talk = &mut self.talk;
        let resume = if talk.phase == Phase::Hidden && std::mem::take(&mut talk.paused_media) {
            self.media_control(platform::MediaControl::Play)
        } else {
            Task::none()
        };
        let talk = &mut self.talk;
        let timer = match &talk.phase {
            Phase::Heard(_) => after(SEND_AFTER, Action::Send(generation)),
            Phase::Said(..) => after(SAY_FOR, Action::Dismiss(generation)),
            _ => Task::none(),
        };
        Task::batch([self.sync_talk(), timer, resume])
    }

    /// Pauses what's playing so Bloop can hear and be heard; `talk(Phase::Hidden)` resumes it.
    pub(super) fn pause_media_for_talk(&mut self) -> Task<Message> {
        if self.talk.paused_media || !self.playing() {
            return Task::none();
        }
        self.talk.paused_media = true;
        self.media_control(platform::MediaControl::Pause)
    }

    pub(super) fn talk_action(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::Opened(id) => {
                if self.talk.window != Some(id) {
                    return Task::none();
                }
                self.talk.ready = true;
                let prepare = window::run(id, platform::prepare_bubble).discard();
                return prepare.chain(self.sync_talk());
            }
            Action::Send(generation) if generation == self.talk.generation => {
                if let Phase::Heard(request) = self.talk.phase.clone() {
                    return self.send_heard(request);
                }
            }
            Action::Dismiss(generation) if generation == self.talk.generation => {
                return self.talk(Phase::Hidden);
            }
            Action::Send(_) | Action::Dismiss(_) => {}
            Action::Close => {
                if self.talk.phase == Phase::Listening {
                    // Closed while listening: whatever the listener hears next for this
                    // wake (the request, or a miss) is dropped, never run or sent.
                    self.wake.cancelled = true;
                }
                return self.talk(Phase::Hidden);
            }
            Action::OpenChat => {
                let hide = self.talk(Phase::Hidden);
                let open = if self.is_open() {
                    Task::none()
                } else {
                    self.present(Event::Shortcut)
                };
                return Task::batch([hide, open]);
            }
        }
        Task::none()
    }

    /// Sends a heard request to the chat's model, keeping any draft in the prompt. With an
    /// attachment or an edit in progress the prompt is busy, so the request goes into it for
    /// the user to send, as before.
    fn send_heard(&mut self, request: String) -> Task<Message> {
        if (self.chat.id, self.chat.profile) != self.talk.heard_for {
            // Another chat or profile was picked during the cancel window.
            return self.talk(Phase::Said(
                Mood::Oops,
                "You switched chats, so I didn't send that.".into(),
            ));
        }
        if self.request.is_some() {
            return self.talk(Phase::Said(
                Mood::Oops,
                "I'm still answering something else.".into(),
            ));
        }
        if self.loading || self.quitting || self.attachment.is_some() || self.editing {
            let hide = self.talk(Phase::Hidden);
            return Task::batch([hide, self.fill_prompt(&request)]);
        }
        if request.len() > MAX_PROMPT {
            return self.talk(Phase::Said(Mood::Oops, "That was too long for me.".into()));
        }
        let draft = std::mem::take(&mut self.input);
        let send = self.send_prompt(request, false);
        self.input = draft;
        if self.request.is_none() {
            // Not sent (no model set up, a deleted profile…): say why.
            let why = if self.status.is_empty() {
                "I couldn't send that.".to_owned()
            } else {
                self.status.clone()
            };
            return Task::batch([send, self.talk(Phase::Said(Mood::Oops, why))]);
        }
        self.talk.request = self.request_id;
        Task::batch([send, self.talk(Phase::Replying)])
    }

    /// Puts `request` after any draft in the prompt and opens the chat; never sends it.
    pub(super) fn fill_prompt(&mut self, request: &str) -> Task<Message> {
        self.editing = false;
        if !self.input.is_empty() && !self.input.ends_with(' ') {
            self.input.push(' ');
        }
        self.input.push_str(request);
        self.status = "Heard you. Press Enter to send.".into();
        let open = if self.is_open() {
            Task::none()
        } else {
            self.present(Event::Shortcut)
        };
        Task::batch([open, iced::widget::operation::focus("prompt")])
    }

    /// Called on animation ticks: a finished reply moves to `Done`, and the overlay leaves
    /// when the chat opens (it shows the same reply) or another request takes over.
    pub(super) fn talk_tick(&mut self) -> Task<Message> {
        if self.talk.visible() && self.presence.state() == super::State::Hidden {
            // Fullscreen or locked: Bloop leaves, and nothing pending runs or is sent (a
            // heard request's timer finds a newer generation; a wake still being heard is
            // dropped when it arrives).
            if self.talk.phase == Phase::Listening {
                self.wake.cancelled = true;
            }
            return self.talk(Phase::Hidden);
        }
        if !matches!(self.talk.phase, Phase::Replying | Phase::Done) {
            return Task::none();
        }
        if self.is_open() || self.request_id != self.talk.request {
            return self.talk(Phase::Hidden);
        }
        if self.talk.phase == Phase::Replying && self.request.is_none() && self.reveal.is_none() {
            let task = self.talk(Phase::Done);
            // Long enough to read: 6 s plus a second per 40 characters, at most 20 s.
            let chars = self.shown_last().chars().count() as u64;
            let wait = Duration::from_millis((6_000 + chars * 25).min(20_000));
            return Task::batch([task, after(wait, Action::Dismiss(self.talk.generation))]);
        }
        Task::none()
    }

    /// Opens, resizes, places and shows the overlay's window, or hides it.
    fn sync_talk(&mut self) -> Task<Message> {
        let want = self.talk.visible().then(|| self.talk.phase.size());
        if want == self.talk.shown {
            return Task::none();
        }
        let Some(id) = self.talk.window else {
            if want.is_none() {
                return Task::none();
            }
            let (id, open) = window::open(settings());
            self.talk.window = Some(id);
            return open.map(|id| Message::Talk(Action::Opened(id)));
        };
        if !self.talk.ready {
            // Still being made; `Opened` syncs again.
            return Task::none();
        }
        let Some(size) = want else {
            self.talk.shown = None;
            return window::run(id, platform::hide_bubble).discard();
        };
        let Some(notch) = self.window else {
            return Task::none();
        };
        self.talk.shown = Some(size);
        // Centred under the notch, wherever the notch sits on its screen.
        let rect = self.notch_rect();
        let centre = rect.x + rect.width / 2.0;
        // Just under the notch as it is now (a sliver after a wake, a pill while busy).
        let top = self.target_size(self.presence.shape()).height + GAP;
        let outline = outlines(size);
        window::run(notch, platform::window_origin).then(move |origin| {
            let outline = outline.clone();
            match origin {
                Some(origin) => window::run(id, move |w| {
                    platform::show_under(w, origin, centre, top, size);
                    platform::shape_many(w, &outline);
                })
                .discard(),
                None => Task::none(),
            }
        })
    }

    /// Bloop's face in the overlay.
    pub(super) fn talk_mood(&self) -> (Mood, f32) {
        let since = self
            .now
            .saturating_duration_since(self.talk.since)
            .as_secs_f32();
        match &self.talk.phase {
            Phase::Listening if since < 0.8 => (Mood::Perk, since),
            Phase::Listening | Phase::Hidden => (Mood::Idle, since),
            Phase::Heard(_) => (Mood::Happy, since),
            Phase::Replying | Phase::Done => self.reply_mood(self.turns.len().saturating_sub(1)),
            Phase::Said(mood, _) => (*mood, since),
        }
    }

    pub(super) fn talk_view(&self) -> Element<'_, Message> {
        // Always the dark notch look: it floats over any app, light or dark.
        let t = Tokens::with_accent(false, self.config.accent);
        let still = self.reduce_motion();
        // Its buttons glow light, like the rest of the dark bubble.
        let (tint, animate) = (super::glow::Tint::over(false), !still);
        let (mood, since) = self.talk_mood();
        let blink = self.blink_until.is_some_and(|until| self.now < until);
        let face = canvas(Mascot {
            mood,
            t: if still {
                0.0
            } else {
                self.now.saturating_duration_since(self.born).as_secs_f32()
            },
            since,
            blink,
            body: t.foreground,
            face: t.background,
            blush: self.config.accent.rgb().map(|_| t.primary),
            look: self.config.look,
        })
        .width(BADGE - 16.0)
        .height(BADGE - 16.0);
        let muted = |words: String| text(words).size(13).color(t.muted_foreground);
        let dots = || {
            canvas(super::live::Dots {
                t: self.now.saturating_duration_since(self.born).as_secs_f32(),
                still,
                color: t.foreground,
            })
            .width(34)
            .height(18)
        };
        let said = |words: String| -> Element<'_, Message> {
            super::prose(words).size(14).color(t.foreground).into()
        };
        let body: Element<'_, Message> = match &self.talk.phase {
            Phase::Hidden => Space::new().into(),
            Phase::Listening => column![muted("Listening… what can I do?".into()), dots()]
                .spacing(6)
                .into(),
            Phase::Heard(request) => column![
                said(format!("“{request}”")),
                row![
                    muted("Asking…".into()),
                    Space::new().width(Length::Fill),
                    super::glow::glow(
                        button(text("Cancel").size(12))
                            .padding([3, 10])
                            .style(move |_: &Theme, status| chip(t, status))
                            .on_press(Message::Talk(Action::Close)),
                        CHIP_RADIUS,
                        tint,
                        animate,
                    ),
                ]
                .align_y(Alignment::Center),
            ]
            .spacing(8)
            .into(),
            Phase::Replying | Phase::Done => {
                let reply = plain(self.shown_last());
                let words: Element<'_, Message> = if reply.trim().is_empty() {
                    if self.talk.phase == Phase::Done && !self.status.is_empty() {
                        said(self.status.clone())
                    } else {
                        dots().into()
                    }
                } else {
                    scrollable(said(reply))
                        .anchor_bottom()
                        .height(Length::Fill)
                        .into()
                };
                let mut body = column![words].spacing(6).height(Length::Fill);
                if self.talk.phase == Phase::Done {
                    body = body.push(muted("Click to open the chat".into()).size(11));
                }
                body.into()
            }
            Phase::Said(_, words) if words.is_empty() => dots().into(),
            Phase::Said(_, words) => said(words.clone()),
        };
        let close = super::glow::glow(
            button(text("×").size(14).color(t.muted_foreground))
                .padding([0, 4])
                .style(|_: &Theme, _| button::Style::default())
                .on_press(Message::Talk(Action::Close)),
            6.0,
            tint,
            animate,
        );
        // The window region (see `outlines`) cuts away everything but the badge and the
        // bubble, so the desktop shows around them.
        let bubble = mouse_area(
            container(
                row![
                    container(body).width(Length::Fill).center_y(Length::Fill),
                    close
                ]
                .height(Length::Fill),
            )
            .padding(iced::Padding {
                top: 8.0,
                right: 8.0,
                bottom: 10.0,
                left: 16.0,
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_: &Theme| container::Style {
                background: Some(Background::Color(t.secondary)),
                ..Default::default()
            }),
        )
        .interaction(iced::mouse::Interaction::Pointer)
        .on_press(Message::Talk(Action::OpenChat));
        let badge = container(face)
            .width(BADGE)
            .height(BADGE)
            .center(BADGE)
            .style(move |_: &Theme| container::Style {
                background: Some(Background::Color(t.background)),
                ..Default::default()
            });
        let tail = column![
            Space::new().height(BADGE / 2.0 - TAIL_HALF),
            canvas(Tail { color: t.secondary })
                .width(TAIL)
                .height(2.0 * TAIL_HALF),
        ];
        row![badge, tail, bubble]
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

const CHIP_RADIUS: f32 = 10.0;

/// The Cancel chip at rest; its glow does the hover.
fn chip(t: Tokens, _status: button::Status) -> button::Style {
    button::Style {
        background: Some(Background::Color(t.background)),
        text_color: t.foreground,
        border: Border {
            radius: CHIP_RADIUS.into(),
            ..Border::default()
        },
        ..Default::default()
    }
}

/// The speech bubble's tail, pointing left at Bloop.
struct Tail {
    color: iced::Color,
}

impl<M> canvas::Program<M> for Tail {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: iced::Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let (w, h) = (bounds.width, bounds.height);
        let tail = canvas::Path::new(|p| {
            p.move_to(iced::Point::new(w + 1.0, 0.0));
            p.line_to(iced::Point::new(3.0, h / 2.0));
            p.line_to(iced::Point::new(w + 1.0, h));
            p.close();
        });
        frame.fill(&tail, self.color);
        vec![frame.into_geometry()]
    }
}

/// A reply as plain text for the small bubble: Markdown markers and fences dropped.
pub fn plain(reply: &str) -> String {
    let mut out = String::with_capacity(reply.len());
    for line in reply.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            continue;
        }
        let line = trimmed.trim_start_matches('#').trim_start();
        let line = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .map_or_else(|| line.to_owned(), |rest| format!("• {rest}"));
        out.push_str(&line.replace("**", "").replace("__", "").replace('`', ""));
        out.push('\n');
    }
    out.trim_end().to_owned()
}

/// The window region of an overlay of `size`, in logical units: Bloop's round badge, and the
/// speech bubble (a rounded rectangle) with its tail pointing back at him.
pub fn outlines(size: Size) -> Vec<Vec<(f32, f32)>> {
    use std::f32::consts::{FRAC_PI_2, PI, TAU};
    let c = BADGE / 2.0;
    let badge = (0..48)
        .map(|i| {
            let a = TAU * i as f32 / 48.0;
            (c + c * a.cos(), c + c * a.sin())
        })
        .collect();
    let left = BADGE + TAIL;
    let r = RADIUS.min((size.width - left) / 2.0).min(size.height / 2.0);
    let steps = 8;
    let arc = |points: &mut Vec<(f32, f32)>, cx: f32, cy: f32, start: f32| {
        for i in 0..=steps {
            let a = start + FRAC_PI_2 * i as f32 / steps as f32;
            points.push((cx + r * a.cos(), cy + r * a.sin()));
        }
    };
    let mut bubble = Vec::with_capacity(4 * (steps + 1) + 3);
    arc(&mut bubble, size.width - r, r, -FRAC_PI_2);
    arc(&mut bubble, size.width - r, size.height - r, 0.0);
    arc(&mut bubble, left + r, size.height - r, FRAC_PI_2);
    // Up the left edge, out to the tail's tip by the badge, and back.
    bubble.push((left, c + TAIL_HALF));
    bubble.push((BADGE + 3.0, c));
    bubble.push((left, c - TAIL_HALF));
    arc(&mut bubble, left + r, r, PI);
    vec![badge, bubble]
}

/// The overlay's window: borderless, hidden until placed under the notch.
fn settings() -> window::Settings {
    #[allow(unused_mut)]
    let mut settings = window::Settings {
        size: SMALL,
        visible: false,
        decorations: false,
        transparent: true,
        resizable: false,
        level: window::Level::AlwaysOnTop,
        exit_on_close_request: false,
        ..Default::default()
    };
    #[cfg(windows)]
    {
        settings.platform_specific.skip_taskbar = true;
    }
    settings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_drops_markdown_markers() {
        assert_eq!(
            plain("# Title\n**Bold** and `code`\n- one\n```rust\nlet x = 1;\n```"),
            "Title\nBold and code\n• one\nlet x = 1;"
        );
    }

    #[test]
    fn outlines_stay_inside_their_size() {
        for size in [SMALL, LARGE] {
            for (x, y) in outlines(size).into_iter().flatten() {
                assert!((-0.01..=size.width + 0.01).contains(&x), "{x}");
                assert!((-0.01..=size.height + 0.01).contains(&y), "{y}");
            }
        }
    }
}
