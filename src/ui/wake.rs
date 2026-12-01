//! "Hey bloop": an opt-in, always-listening wake phrase. The platform `Listener` cuts the
//! microphone into speech bursts with a cheap voice detector; only bursts of up to 4 s reach
//! the Fast (tiny) Whisper model, primed with "Hey bloop." to spell the name right.
//!
//! What follows the wake phrase never goes to a model by itself (a false wake would send
//! room talk to the cloud): quick commands ("remind me…", "todo…") run locally, anything
//! else lands in the prompt for the user to send. Listening pauses in fullscreen, while
//! dictating and while music plays.

use super::{Island, Message, dictation::Phase, live::Notice};
use crate::{platform, presence::Event, presence::State as Presence};
use bloop::dictation;
use iced::{Task, widget};

/// Longest burst checked for the wake phrase.
#[cfg(feature = "dictation")]
const WAKE_MAX_SAMPLES: usize = 4 * dictation::SAMPLE_RATE as usize;
/// How long to wait for the request after a bare "Hey bloop".
#[cfg(feature = "dictation")]
const AWAIT_REQUEST: std::time::Duration = std::time::Duration::from_secs(8);

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(not(feature = "dictation"), allow(dead_code))]
pub enum WakeEvent {
    /// "Hey bloop" alone: listening for the request.
    Woke,
    /// What was asked, with or without a pause after the wake phrase.
    Request(String),
    /// Woke, but nothing usable followed.
    Missed,
    Error(String),
}

#[derive(Debug, Clone)]
pub enum Action {
    Toggle(bool),
    Event(WakeEvent),
}

#[derive(Debug, Default)]
pub struct State {
    listener: Option<platform::Listener>,
    pub error: String,
}

impl Island {
    /// The wake pass always uses Fast (tiny): larger models primed with "Hey bloop." tend to
    /// leave the wake phrase out of what they write, so they'd never wake.
    pub(super) fn wake_model(&self) -> Option<std::path::PathBuf> {
        let dir = self.db_path.as_ref()?.parent()?;
        dictation::is_installed(dir, dictation::Model::Tiny)
            .then(|| dictation::model_path(dir, dictation::Model::Tiny))
    }

    /// Fullscreen or locked, dictating, or music playing: the microphone closes.
    fn wake_paused(&self) -> bool {
        self.presence.state() == Presence::Hidden
            || self.dictation.phase != Phase::Idle
            || self
                .now_playing
                .track
                .as_ref()
                .is_some_and(|track| track.playing)
    }

    /// Updates only the pause state (cheap; called on media and dictation changes).
    pub(super) fn sync_wake_pause(&self) {
        if let Some(listener) = &self.wake.listener {
            listener.set_paused(self.wake_paused());
        }
    }

    /// Starts or stops listening to match the setting, then syncs the pause state.
    pub(super) fn sync_wake(&mut self) -> Task<Message> {
        let want = self.config.wake_word && dictation::AVAILABLE;
        let model = want.then(|| self.wake_model()).flatten();
        let task = match (&self.wake.listener, model) {
            (None, Some(model)) => self.start_wake(model),
            (Some(_), None) => {
                // Dropping the listener closes the microphone; the wake thread then ends.
                self.wake.listener = None;
                Task::none()
            }
            _ => Task::none(),
        };
        self.sync_wake_pause();
        task
    }

    fn start_wake(&mut self, model: std::path::PathBuf) -> Task<Message> {
        let (segments_tx, segments_rx) = std::sync::mpsc::channel();
        self.wake.listener = Some(platform::Listener::start(segments_tx));
        self.wake.error.clear();
        let language = match self.config.dictation_language.as_str() {
            "auto" => "en".to_owned(),
            other => other.to_owned(),
        };
        let stream = iced::stream::channel(
            16,
            move |mut out: iced::futures::channel::mpsc::Sender<Action>| async move {
                use iced::futures::SinkExt;
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
                let spawned = std::thread::Builder::new()
                    .name("bloop-wake".into())
                    .spawn(move || wake_loop(&model, &language, &segments_rx, &tx));
                if let Err(error) = spawned {
                    let _ = out
                        .send(Action::Event(WakeEvent::Error(error.to_string())))
                        .await;
                    return;
                }
                while let Some(event) = rx.recv().await {
                    if out.send(Action::Event(event)).await.is_err() {
                        return;
                    }
                }
            },
        );
        Task::run(stream, Message::Wake)
    }

    pub(super) fn wake_action(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::Toggle(on) => {
                let save = self.apply_live(move |c| c.wake_word = on);
                if on && self.wake_model().is_none() {
                    self.dictation.notice = "\"Hey bloop\" needs the Fast model (75 MB); \
                                             it starts when the download finishes."
                        .into();
                }
                let sync = self.sync_wake();
                return Task::batch([save, sync]);
            }
            Action::Event(WakeEvent::Woke) => {
                return self.pin_notice(Notice::Listening, "Listening… what can I do?".into());
            }
            Action::Event(WakeEvent::Request(text)) => {
                let unpin = self.present(Event::Pin(None));
                let command = bloop::companion::parse_command(
                    &text,
                    bloop::model::unix_seconds(),
                    platform::utc_offset_secs(),
                );
                if let Some(command) = command {
                    let run = self.run_command(command);
                    return Task::batch([unpin, run]);
                }
                // Never sent by itself: the user reads it and presses Enter. Added after any
                // draft rather than replacing it, and never into an edit of the last message.
                self.editing = false;
                if !self.input.is_empty() && !self.input.ends_with(' ') {
                    self.input.push(' ');
                }
                self.input.push_str(&text);
                self.status = "Heard you. Press Enter to send.".into();
                let open = if self.is_open() {
                    Task::none()
                } else {
                    self.present(Event::Shortcut)
                };
                return Task::batch([unpin, open, widget::operation::focus("prompt")]);
            }
            Action::Event(WakeEvent::Missed) => {
                let unpin = self.present(Event::Pin(None));
                let peek = self.notify(Notice::Listening, "Didn't catch that".into());
                return Task::batch([unpin, peek]);
            }
            Action::Event(WakeEvent::Error(error)) => {
                if self.wake.error != error {
                    self.wake.error = error.clone();
                    return self.notify(Notice::Error, format!("\"Hey bloop\": {error}"));
                }
            }
        }
        Task::none()
    }
}

/// The wake thread: keeps the model loaded and checks each speech burst.
#[cfg(feature = "dictation")]
fn wake_loop(
    model: &std::path::Path,
    language: &str,
    segments: &std::sync::mpsc::Receiver<Result<Vec<f32>, String>>,
    events: &tokio::sync::mpsc::UnboundedSender<WakeEvent>,
) {
    use std::sync::mpsc::RecvTimeoutError;
    let send = |event| events.send(event).is_ok();
    let engine = match dictation::Engine::load(model) {
        Ok(engine) => engine,
        Err(error) => {
            send(WakeEvent::Error(error));
            return;
        }
    };
    let mut awaiting: Option<std::time::Instant> = None;
    loop {
        let next = match awaiting {
            Some(deadline) => {
                segments.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            }
            None => segments.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let alive = match next {
            Err(RecvTimeoutError::Timeout) => {
                awaiting = None;
                send(WakeEvent::Missed)
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Ok(Err(error)) => send(WakeEvent::Error(error)),
            Ok(Ok(burst)) if awaiting.is_some() => {
                awaiting = None;
                match engine.transcribe(&burst, language, None, 4) {
                    Ok(text) if !text.is_empty() => send(WakeEvent::Request(text)),
                    Ok(_) => send(WakeEvent::Missed),
                    Err(error) => send(WakeEvent::Error(error)),
                }
            }
            Ok(Ok(burst)) if burst.len() > WAKE_MAX_SAMPLES => true,
            Ok(Ok(burst)) => match engine.transcribe(&burst, language, Some("Hey bloop."), 2) {
                Ok(heard) => match dictation::wake_match(&heard) {
                    Some(rest) if rest.chars().filter(|c| c.is_alphanumeric()).count() >= 2 => {
                        send(WakeEvent::Request(rest))
                    }
                    Some(_) => {
                        awaiting = Some(std::time::Instant::now() + AWAIT_REQUEST);
                        send(WakeEvent::Woke)
                    }
                    None => true,
                },
                Err(error) => send(WakeEvent::Error(error)),
            },
        };
        if !alive {
            return;
        }
    }
}

#[cfg(not(feature = "dictation"))]
fn wake_loop(
    _model: &std::path::Path,
    _language: &str,
    _segments: &std::sync::mpsc::Receiver<Result<Vec<f32>, String>>,
    events: &tokio::sync::mpsc::UnboundedSender<WakeEvent>,
) {
    let _ = events.send(WakeEvent::Error(
        "This build of bloop can't listen for \"Hey bloop\".".into(),
    ));
}
