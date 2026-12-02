//! Dictation in the app: the two shortcuts (type into the app in front, or into bloop's
//! prompt), hold-to-talk or tap-to-toggle, the Dictation settings page and the model
//! download. Recording, transcription and typing run off the UI thread.

use super::{Island, Message, field, live, live::Notice};
use crate::{icons::Icon, platform, presence::Event, style::Variant};
use bloop::dictation::{self, Model};
use iced::{
    Alignment, Element, Length, Task,
    widget::{self, column, pick_list, row, text, toggler},
};
use std::sync::{Arc, Mutex};

/// Runs `work` on a dedicated thread. Dictation steps can take seconds (opening the
/// microphone, transcribing, waiting for modifier keys), and tokio's blocking pool is kept
/// for CLI pipes (`bloop::cli::BLOCKING_THREADS`).
async fn off_thread<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("bloop-dictation".into())
        .spawn(move || {
            let _ = tx.send(work());
        })
        .map_err(|e| e.to_string())?;
    rx.await
        .map_err(|_| "Dictation stopped unexpectedly.".to_owned())?
}

/// Whisper language choices offered on the page (`auto` detects).
const LANGUAGES: [(&str, &str); 12] = [
    ("auto", "Detect automatically"),
    ("en", "English"),
    ("de", "German"),
    ("fr", "French"),
    ("es", "Spanish"),
    ("it", "Italian"),
    ("pt", "Portuguese"),
    ("nl", "Dutch"),
    ("sq", "Albanian"),
    ("tr", "Turkish"),
    ("pl", "Polish"),
    ("ja", "Japanese"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Idle,
    /// The microphone is opening.
    Starting,
    Listening,
    Transcribing,
}

#[derive(Debug, Clone)]
pub enum Action {
    Hotkey {
        prompt: bool,
        pressed: bool,
    },
    /// The notch's mic button: starts or finishes dictating into the prompt.
    MicButton,
    Started(Result<(), String>),
    Transcribed(Result<String, String>),
    Typed(Result<(), String>, String),
    /// Download a model (the chosen one, or Fast for "Hey bloop").
    Download(Model),
    Progress(f32),
    Downloaded(Result<(), String>),
    SetModel(Model),
    SetHold(bool),
    SetLanguage(Language),
    TypingShortcut(String),
    PromptShortcut(String),
    SaveShortcuts,
}

/// A language choice for the pick list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Language(pub &'static str, &'static str);

impl std::fmt::Display for Language {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.1)
    }
}

#[derive(Debug, Default)]
pub struct State {
    pub phase: Phase,
    /// Target of the current dictation: bloop's prompt, or the window in front.
    pub(super) prompt: bool,
    window: isize,
    /// A hold-to-talk release that arrived while the microphone was still opening.
    pub(super) stop_requested: bool,
    recorder: Arc<Mutex<Option<platform::Recorder>>>,
    /// How loud the microphone is, written by the recording thread.
    pub(super) level: platform::MicLevel,
    /// `level` smoothed on animation ticks, for the bars and the orb.
    pub(super) smoothed: f32,
    /// The bubble by the text cursor (created on first use, then hidden and reused).
    pub(super) bubble: Option<iced::window::Id>,
    pub(super) bubble_shown: bool,
    /// The bubble's window exists (its `BubbleOpened` arrived), so it can be shown.
    pub(super) bubble_ready: bool,
    pub download: Option<f32>,
    pub notice: String,
    pub error: String,
    /// Shortcut drafts; `None` shows the saved value.
    typing_draft: Option<String>,
    prompt_draft: Option<String>,
}

impl Island {
    fn data_dir(&self) -> Option<std::path::PathBuf> {
        self.db_path.as_ref()?.parent().map(|p| p.to_path_buf())
    }

    fn model_ready(&self) -> bool {
        self.data_dir()
            .is_some_and(|dir| dictation::is_installed(&dir, self.config.dictation_model))
    }

    pub(super) fn dictation_action(&mut self, action: Action) -> Task<Message> {
        let step = self.dictation_step(action);
        let bubble = self.sync_bubble();
        Task::batch([step, bubble])
    }

    /// Shows the bubble by the text cursor while dictating into another app (listening or
    /// transcribing), and hides it otherwise. The window is made once, hidden and reused.
    fn sync_bubble(&mut self) -> Task<Message> {
        let d = &mut self.dictation;
        let want = !d.prompt && matches!(d.phase, Phase::Listening | Phase::Transcribing);
        if want == d.bubble_shown {
            return Task::none();
        }
        let Some(id) = d.bubble else {
            if !want {
                return Task::none();
            }
            let (id, open) = iced::window::open(bubble_settings());
            d.bubble = Some(id);
            return open.map(Message::BubbleOpened);
        };
        if !d.bubble_ready {
            // Still being created; `bubble_opened` syncs again.
            return Task::none();
        }
        d.bubble_shown = want;
        if want {
            let target = d.window;
            let outline = live::pill_outline(live::BUBBLE);
            // Shown first, then cut: the caret's screen may have another scale.
            iced::window::run(id, move |w| {
                platform::show_bubble(w, target);
                platform::shape(w, &outline);
            })
            .discard()
        } else {
            iced::window::run(id, platform::hide_bubble).discard()
        }
    }

    pub(super) fn bubble_opened(&mut self, id: iced::window::Id) -> Task<Message> {
        if self.dictation.bubble != Some(id) {
            return Task::none();
        }
        self.dictation.bubble_ready = true;
        let prepare = iced::window::run(id, platform::prepare_bubble).discard();
        let show = self.sync_bubble();
        prepare.chain(show)
    }

    fn dictation_step(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::MicButton => {
                return match self.dictation.phase {
                    Phase::Idle => self.start_dictation(true),
                    Phase::Listening => self.finish_dictation(),
                    Phase::Starting => {
                        self.dictation.stop_requested = true;
                        Task::none()
                    }
                    Phase::Transcribing => Task::none(),
                };
            }
            Action::Hotkey { prompt, pressed } => {
                let hold = self.config.dictation_hold;
                let d = &mut self.dictation;
                match (d.phase, pressed, hold) {
                    (Phase::Idle, true, _) => return self.start_dictation(prompt),
                    // Hold: release finishes. Toggle: the next press finishes.
                    (Phase::Listening, false, true) | (Phase::Listening, true, false)
                        if d.prompt == prompt =>
                    {
                        return self.finish_dictation();
                    }
                    (Phase::Starting, false, true) | (Phase::Starting, true, false)
                        if d.prompt == prompt =>
                    {
                        d.stop_requested = true;
                    }
                    _ => {}
                }
            }
            Action::Started(Ok(())) => {
                self.dictation.phase = Phase::Listening;
                if std::mem::take(&mut self.dictation.stop_requested) {
                    return self.finish_dictation();
                }
                let words = if self.config.dictation_hold {
                    "Listening… let go to finish"
                } else {
                    "Listening… press again to finish"
                };
                return self.pin_notice(Notice::Listening, words.into());
            }
            Action::Started(Err(error)) => {
                self.dictation.phase = Phase::Idle;
                self.dictation.stop_requested = false;
                self.dictation.error = error.clone();
                return self.notify(Notice::Error, error);
            }
            Action::Transcribed(result) => {
                self.dictation.phase = Phase::Idle;
                let unpin = self.present(Event::Pin(None));
                let text = match result {
                    Ok(text) if text.is_empty() => {
                        let peek = self.notify(Notice::Listening, "Didn't catch that".into());
                        return Task::batch([unpin, peek]);
                    }
                    Ok(text) => text,
                    Err(error) => {
                        self.dictation.error = error.clone();
                        let peek = self.notify(Notice::Error, error);
                        return Task::batch([unpin, peek]);
                    }
                };
                self.dictation.error.clear();
                if self.dictation.prompt {
                    if !self.input.is_empty() && !self.input.ends_with(' ') {
                        self.input.push(' ');
                    }
                    self.input.push_str(&text);
                    // Open on the chat, also when dictation started from the Controls slide.
                    let open = if self.is_open() {
                        self.set_panel(super::slides::Panel::Chat)
                    } else {
                        self.present(Event::Shortcut)
                    };
                    return Task::batch([unpin, open, widget::operation::focus("prompt")]);
                }
                let window = self.dictation.window;
                let typed = text.clone();
                let typing = Task::perform(
                    off_thread(move || platform::type_text(&typed, window)),
                    move |result| Message::Dictation(Action::Typed(result, text.clone())),
                );
                return Task::batch([unpin, typing]);
            }
            Action::Typed(Ok(()), _) => {}
            Action::Typed(Err(error), text) => {
                // Nothing is lost: the text goes to the clipboard instead.
                let said = format!("{error} Copied it instead.");
                self.dictation.error = said.clone();
                let peek = self.notify(Notice::Error, said);
                return Task::batch([iced::clipboard::write(text), peek]);
            }
            Action::Download(model) => {
                let Some(dir) = self.data_dir() else {
                    self.dictation.error = "Storage is unavailable.".into();
                    return Task::none();
                };
                if self.dictation.download.is_some() {
                    return Task::none();
                }
                self.dictation.download = Some(0.0);
                self.dictation.error.clear();
                let stream = iced::stream::channel(
                    8,
                    move |mut output: iced::futures::channel::mpsc::Sender<Action>| async move {
                        use iced::futures::SinkExt;
                        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
                        let job = tokio::spawn(async move {
                            dictation::download(&dir, model, |p| {
                                let _ = tx.send(p);
                            })
                            .await
                        });
                        while let Some(p) = rx.recv().await {
                            let _ = output.send(Action::Progress(p)).await;
                        }
                        let result = job.await.map_err(|e| e.to_string()).and_then(|r| r);
                        let _ = output.send(Action::Downloaded(result.map(|_| ()))).await;
                    },
                );
                return Task::run(stream, Message::Dictation);
            }
            Action::Progress(p) => self.dictation.download = Some(p),
            Action::Downloaded(result) => {
                self.dictation.download = None;
                match result {
                    Ok(()) => {
                        self.dictation.notice = "Speech model ready.".into();
                        // Switched on from the notch: say it's listening there too (the
                        // caller's `sync_wake` starts it).
                        let peek = if self.config.wake_word && self.wake_model().is_some() {
                            self.notify(Notice::Listening, "\"Hey bloop\" is listening".into())
                        } else {
                            Task::none()
                        };
                        // First setup: offer sensible shortcuts if none are set.
                        if self.config.dictation_shortcut.is_empty()
                            && self.config.dictate_prompt_shortcut.is_empty()
                        {
                            let save = self.apply_live(|c| {
                                c.dictation_shortcut = "Ctrl+Alt+D".into();
                                c.dictate_prompt_shortcut = "Ctrl+Alt+Shift+D".into();
                            });
                            self.apply_shortcuts();
                            return Task::batch([save, peek]);
                        }
                        return peek;
                    }
                    Err(error) => {
                        self.dictation.error = error.clone();
                        if self.config.wake_word {
                            // Switched on from the notch: the failure shows there too.
                            return self.notify(
                                Notice::Error,
                                format!("Couldn't download the speech model: {error}"),
                            );
                        }
                    }
                }
            }
            Action::SetModel(model) => return self.apply_live(move |c| c.dictation_model = model),
            Action::SetHold(hold) => return self.apply_live(move |c| c.dictation_hold = hold),
            Action::SetLanguage(language) => {
                return self.apply_live(move |c| c.dictation_language = language.0.into());
            }
            Action::TypingShortcut(v) => self.dictation.typing_draft = Some(v),
            Action::PromptShortcut(v) => self.dictation.prompt_draft = Some(v),
            Action::SaveShortcuts => {
                let typing = self
                    .dictation
                    .typing_draft
                    .take()
                    .unwrap_or_else(|| self.config.dictation_shortcut.clone());
                let prompt = self
                    .dictation
                    .prompt_draft
                    .take()
                    .unwrap_or_else(|| self.config.dictate_prompt_shortcut.clone());
                let (typing, prompt) = (typing.trim().to_owned(), prompt.trim().to_owned());
                for value in [&typing, &prompt] {
                    if !value.is_empty()
                        && let Err(error) = platform::validate_shortcut(value)
                    {
                        self.dictation.error = format!("{value}: {error}");
                        return Task::none();
                    }
                }
                if !typing.is_empty() && typing == prompt {
                    self.dictation.error = "Use two different shortcuts.".into();
                    return Task::none();
                }
                self.dictation.error.clear();
                let save = self.apply_live(move |c| {
                    c.dictation_shortcut = typing.clone();
                    c.dictate_prompt_shortcut = prompt.clone();
                });
                self.apply_shortcuts();
                return save;
            }
        }
        Task::none()
    }

    fn start_dictation(&mut self, prompt: bool) -> Task<Message> {
        if !dictation::AVAILABLE {
            return self.notify(Notice::Error, "This build of bloop can't dictate.".into());
        }
        if !self.model_ready() {
            // First use: open the page with the Download button.
            self.dictation.notice =
                "Download a speech model to start dictating. It turns on the shortcuts too.".into();
            return self.update(Message::ShowDictationSetup);
        }
        let d = &mut self.dictation;
        d.phase = Phase::Starting;
        d.prompt = prompt;
        d.stop_requested = false;
        d.window = platform::foreground_window();
        let slot = d.recorder.clone();
        let level = d.level.clone();
        Task::perform(
            off_thread(move || {
                let recorder = platform::Recorder::start(level)?;
                *slot.lock().unwrap() = Some(recorder);
                Ok(())
            }),
            |result| Message::Dictation(Action::Started(result)),
        )
    }

    fn finish_dictation(&mut self) -> Task<Message> {
        self.dictation.phase = Phase::Transcribing;
        let slot = self.dictation.recorder.clone();
        let model = self
            .data_dir()
            .map(|dir| dictation::model_path(&dir, self.config.dictation_model));
        let language = self.config.dictation_language.clone();
        let pin = self.present(Event::Pin(Some("Transcribing…".into())));
        let work = Task::perform(
            off_thread(move || {
                let recorder = slot.lock().unwrap().take().ok_or("Not recording.")?;
                let audio = recorder.finish()?;
                let model = model.ok_or("Storage is unavailable.")?;
                dictation::transcribe(&model, &audio, &language)
            }),
            |result| Message::Dictation(Action::Transcribed(result)),
        );
        Task::batch([pin, work])
    }

    pub(super) fn dictation_page(&self) -> Element<'_, Message> {
        let t = self.tokens();
        let note = |s: String| text(s).size(12).color(t.muted_foreground);
        let d = &self.dictation;
        let mut page = column![note(
            "Speak instead of typing. Speech is turned into text on this computer with \
             Whisper; nothing you say leaves it."
                .into()
        )]
        .spacing(20);
        if !dictation::AVAILABLE {
            page = page.push(
                text("This build of bloop was made without dictation.")
                    .size(13)
                    .color(t.destructive),
            );
        }
        if !d.error.is_empty() {
            page = page.push(text(&d.error).size(13).color(t.destructive));
        } else if !d.notice.is_empty() {
            page = page.push(note(d.notice.clone()));
        }

        let model = self.config.dictation_model;
        let installed = self.model_ready();
        let status: Element<'_, Message> = match d.download {
            Some(p) => note(format!("Downloading… {:.0}%", p * 100.0)).into(),
            None if installed => note("Installed.".into()).into(),
            None => row![
                self.icon_action(
                    Icon::Download,
                    "Download",
                    "Download the speech model",
                    Variant::Primary,
                    Some(Message::Dictation(Action::Download(model))),
                ),
                note(format!(
                    "One-time download from the whisper.cpp project on Hugging Face, \
                     checked before use ({} MB).",
                    model.bytes() / 1_000_000
                )),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .into(),
        };
        page = page.push(field(
            "Speech model",
            column![
                pick_list(Model::ALL, Some(model), |m| Message::Dictation(
                    Action::SetModel(m)
                ))
                .text_size(14),
                status,
            ]
            .spacing(8),
        ));

        let typing = d
            .typing_draft
            .as_deref()
            .unwrap_or(&self.config.dictation_shortcut);
        let prompt = d
            .prompt_draft
            .as_deref()
            .unwrap_or(&self.config.dictate_prompt_shortcut);
        let dirty = d.typing_draft.is_some() || d.prompt_draft.is_some();
        page = page.push(field(
            "Shortcuts",
            column![
                row![
                    text("Type where my cursor is").size(13).width(Length::Fill),
                    self.input("Off", typing, |v| Message::Dictation(
                        Action::TypingShortcut(v)
                    ))
                    .width(200),
                ]
                .align_y(Alignment::Center),
                row![
                    text("Dictate into bloop's prompt")
                        .size(13)
                        .width(Length::Fill),
                    self.input("Off", prompt, |v| Message::Dictation(
                        Action::PromptShortcut(v)
                    ))
                    .width(200),
                ]
                .align_y(Alignment::Center),
                row![
                    self.button("Save shortcuts", Variant::Outline)
                        .on_press_maybe(dirty.then_some(Message::Dictation(Action::SaveShortcuts))),
                    note("For example Ctrl+Alt+D. Leave empty to turn one off.".into()),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                toggler(self.config.dictation_hold)
                    .label("Hold the shortcut while speaking (off: tap to start, tap to stop)")
                    .text_size(14)
                    .on_toggle(|on| Message::Dictation(Action::SetHold(on))),
            ]
            .spacing(10),
        ));

        page = page.push(field(
            "Hey bloop",
            column![
                toggler(self.config.wake_word)
                    .label("Listen for \"Hey bloop\"")
                    .text_size(14)
                    .on_toggle(|on| Message::Wake(super::wake::Action::Toggle(on))),
                note(
                    "Say \"Hey bloop\" and then what you need: \"Hey bloop, remind me at 6 to \
                     call Sam\" runs right away. For anything else, Bloop shows what he heard \
                     under the notch for a moment (with Cancel), then asks your chat's model \
                     and says the reply in a bubble. It listens on this computer only, and Windows shows the microphone \
                     in use while it's on. It pauses in fullscreen and while you dictate. \
                     Waking it pauses music or videos until Bloop is done."
                        .into()
                ),
            ]
            .spacing(6),
        ));
        if self.config.wake_word && self.wake_model().is_none() && d.download.is_none() {
            page = page.push(
                self.button(
                    "Download the Fast model for \"Hey bloop\"",
                    Variant::Outline,
                )
                .on_press(Message::Dictation(Action::Download(Model::Tiny))),
            );
        }
        if !self.wake.error.is_empty() {
            page = page.push(text(&self.wake.error).size(13).color(t.destructive));
        }

        let languages: Vec<Language> = LANGUAGES.iter().map(|&(c, n)| Language(c, n)).collect();
        let current = languages
            .iter()
            .copied()
            .find(|l| l.0 == self.config.dictation_language);
        page = page.push(field(
            "Language",
            pick_list(languages, current, |l| {
                Message::Dictation(Action::SetLanguage(l))
            })
            .text_size(14),
        ));
        page.push(note(
            "Typing goes only to the window you were in when you pressed the shortcut. If you \
             switch windows, the text is copied to the clipboard instead."
                .into(),
        ))
        .into()
    }
}

/// The dictation bubble's window: small, borderless, hidden until placed by the caret.
fn bubble_settings() -> iced::window::Settings {
    #[allow(unused_mut)]
    let mut settings = iced::window::Settings {
        size: live::BUBBLE,
        visible: false,
        decorations: false,
        transparent: true,
        resizable: false,
        level: iced::window::Level::AlwaysOnTop,
        exit_on_close_request: false,
        ..Default::default()
    };
    #[cfg(windows)]
    {
        settings.platform_specific.skip_taskbar = true;
    }
    settings
}
