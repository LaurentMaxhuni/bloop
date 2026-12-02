//! "Hey bloop": an opt-in, always-listening wake phrase. The platform `Listener` cuts the
//! microphone into speech bursts with a cheap voice detector; only bursts of up to 4 s reach
//! the Fast (tiny) Whisper model, primed with "Hey bloop." to spell the name right.
//!
//! Quick commands ("remind me…", "todo…") run locally. Anything else shows in Bloop's voice
//! overlay (`talk.rs`) for a moment with a Cancel button and is then sent to the chat's model;
//! the overlay shows Bloop thinking, then saying the reply. Listening pauses in fullscreen
//! and while dictating. It keeps listening while media plays, and a wake pauses the media
//! until Bloop is done (`talk.rs` resumes it).

use super::{Island, Message, dictation::Phase, live::Notice, talk};
use crate::mascot::Mood;
use crate::{platform, presence::Event, presence::State as Presence};
use bloop::dictation;
use iced::Task;

/// The longest Bloop listens for one request after "Hey bloop", however the sound goes.
#[cfg(feature = "dictation")]
const LONGEST_LISTEN: std::time::Duration = std::time::Duration::from_secs(20);
/// How long to wait for (more of) the request after "Hey bloop".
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
    /// An event from the listener session with this number; dropped unless that session is
    /// still the one listening (a late reply from a stopped one must never send anything).
    From(u64, WakeEvent),
}

#[derive(Debug, Default)]
pub struct State {
    listener: Option<platform::Listener>,
    /// Numbers listener sessions; bumped whenever one starts or stops.
    session: u64,
    pub error: String,
    /// The user closed the overlay while Bloop was listening: drop this wake's outcome.
    pub(super) cancelled: bool,
}

impl Island {
    /// The wake pass always uses Fast (tiny): larger models primed with "Hey bloop." tend to
    /// leave the wake phrase out of what they write, so they'd never wake.
    pub(super) fn wake_model(&self) -> Option<std::path::PathBuf> {
        let dir = self.db_path.as_ref()?.parent()?;
        dictation::is_installed(dir, dictation::Model::Tiny)
            .then(|| dictation::model_path(dir, dictation::Model::Tiny))
    }

    /// Fullscreen or locked, or dictating: the microphone closes. Media playing doesn't
    /// pause it (a browser tab playing counts, so it would hardly ever listen); a wake
    /// pauses the media instead.
    pub(super) fn wake_paused(&self) -> bool {
        self.presence.state() == Presence::Hidden || self.dictation.phase != Phase::Idle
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
                self.wake.session += 1;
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
        self.wake.session += 1;
        let session = self.wake.session;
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
                        .send(Action::From(session, WakeEvent::Error(error.to_string())))
                        .await;
                    return;
                }
                while let Some(event) = rx.recv().await {
                    if out.send(Action::From(session, event)).await.is_err() {
                        return;
                    }
                }
            },
        );
        Task::run(stream, Message::Wake)
    }

    pub(super) fn wake_action(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::From(session, event) => {
                let current = self.wake.listener.is_some() && session == self.wake.session;
                // Paused (fullscreen, locked): an outcome still in flight is dropped too.
                let listening = self.presence.state() != Presence::Hidden;
                if current && self.config.wake_word && listening {
                    return self.wake_action(Action::Event(event));
                }
                Task::none()
            }
            Action::Toggle(on) => {
                let save = self.apply_live(move |c| c.wake_word = on);
                let mut fetch = Task::none();
                if on && self.wake_model().is_none() {
                    if dictation::AVAILABLE {
                        // It can't listen without the Fast model: fetch it now (the user just
                        // asked for this), and say so on the notch, not only on the Dictation
                        // page.
                        let said = "\"Hey bloop\" needs the Fast model (75 MB). Downloading it; \
                                    listening starts when it's done.";
                        self.dictation.notice = said.into();
                        let peek = self.notify(Notice::Listening, said.into());
                        let download = self.update(Message::Dictation(
                            super::dictation::Action::Download(dictation::Model::Tiny),
                        ));
                        fetch = Task::batch([peek, download]);
                    } else {
                        self.dictation.notice =
                            "\"Hey bloop\" needs the Fast model and a build with dictation.".into();
                    }
                }
                let hide = if on {
                    Task::none()
                } else {
                    // Turned off mid-conversation: let go of the overlay and any pin.
                    let unpin = self.present(Event::Pin(None));
                    Task::batch([unpin, self.talk(talk::Phase::Hidden)])
                };
                let sync = self.sync_wake();
                Task::batch([save, fetch, hide, sync])
            }
            Action::Event(WakeEvent::Request(_) | WakeEvent::Missed) if self.wake.cancelled => {
                self.wake.cancelled = false;
                Task::none()
            }
            Action::Event(WakeEvent::Woke) => {
                self.wake.cancelled = false;
                let hush = self.pause_media_for_talk();
                Task::batch([hush, self.talk(talk::Phase::Listening)])
            }
            Action::Event(WakeEvent::Request(text)) => {
                let command = bloop::companion::parse_command(
                    &text,
                    bloop::model::unix_seconds(),
                    platform::utc_offset_secs(),
                );
                if let Some(command) = command {
                    // Quick commands run here; Bloop says what was done.
                    self.status.clear();
                    let run = self.run_command(command);
                    let said = if self.status.is_empty() {
                        talk::Phase::Hidden
                    } else {
                        talk::Phase::Said(Mood::Happy, self.status.clone())
                    };
                    return Task::batch([run, self.talk(said)]);
                }
                // Shown for a moment with Cancel, then sent (see `talk::SEND_AFTER`).
                let hush = self.pause_media_for_talk();
                Task::batch([hush, self.talk(talk::Phase::Heard(text))])
            }
            Action::Event(WakeEvent::Missed) => self.talk(talk::Phase::Said(
                Mood::Oops,
                "Sorry, I didn't catch that.".into(),
            )),
            Action::Event(WakeEvent::Error(error)) => {
                let hide = if self.talk.phase == talk::Phase::Listening {
                    self.talk(talk::Phase::Hidden)
                } else {
                    Task::none()
                };
                if self.wake.error != error {
                    self.wake.error = error.clone();
                    let peek = self.notify(Notice::Error, format!("\"Hey bloop\": {error}"));
                    return Task::batch([hide, peek]);
                }
                hide
            }
        }
    }
}

/// The wake thread: keeps the model loaded and checks each speech burst (`dictation::Waker`
/// makes the decisions).
#[cfg(feature = "dictation")]
fn wake_loop(
    model: &std::path::Path,
    language: &str,
    segments: &std::sync::mpsc::Receiver<Result<dictation::Segment, String>>,
    events: &tokio::sync::mpsc::UnboundedSender<WakeEvent>,
) {
    use dictation::Heard;
    use std::sync::mpsc::RecvTimeoutError;
    let send = |event| events.send(event).is_ok();
    let engine = match dictation::Engine::load(model) {
        Ok(engine) => engine,
        Err(error) => {
            send(WakeEvent::Error(error));
            return;
        }
    };
    let mut waker = dictation::Waker::default();
    // When the current request has to be finished by.
    let mut until: Option<std::time::Instant> = None;
    loop {
        let next = if waker.waiting() {
            let now = std::time::Instant::now();
            let end = *until.get_or_insert(now + LONGEST_LISTEN);
            let wait = AWAIT_REQUEST.min(end.saturating_duration_since(now));
            segments.recv_timeout(wait)
        } else {
            until = None;
            segments.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        let heard = match next {
            Err(RecvTimeoutError::Timeout) => Ok(waker.timeout()),
            Err(RecvTimeoutError::Disconnected) => return,
            Ok(Err(error)) => Err(error),
            Ok(Ok(burst)) => waker.burst(&burst.samples, burst.continues, |samples, prompt| {
                // The wake check runs on every burst, so it uses fewer threads.
                let threads = if prompt.is_some() { 2 } else { 4 };
                engine.transcribe(samples, language, prompt, threads)
            }),
        };
        let alive = match heard {
            Ok(None) => true,
            Ok(Some(Heard::Woke)) => send(WakeEvent::Woke),
            Ok(Some(Heard::Request(text))) => send(WakeEvent::Request(text)),
            Ok(Some(Heard::Missed)) => send(WakeEvent::Missed),
            Err(error) => send(WakeEvent::Error(error)),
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
    _segments: &std::sync::mpsc::Receiver<Result<dictation::Segment, String>>,
    events: &tokio::sync::mpsc::UnboundedSender<WakeEvent>,
) {
    let _ = events.send(WakeEvent::Error(
        "This build of bloop can't listen for \"Hey bloop\".".into(),
    ));
}
