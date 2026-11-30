//! The notch's audio controls: what's playing (any app that reports to Windows' media
//! overlay: Spotify, browsers, …) with previous / play-pause / next, and the speakers'
//! volume. Updates arrive as platform events; nothing here polls.

use super::{Island, Message};
use crate::{icons::Icon, platform::MediaControl, style::MEDIUM};
use iced::{
    Alignment, Element, Length, Task,
    widget::{Space, column, row, slider, text},
};

impl Island {
    pub(super) fn media_control(&mut self, control: MediaControl) -> Task<Message> {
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
                }
            }
            _ => {}
        }
        if let Some(controller) = &self.controller {
            controller.media(control);
        }
        Task::none()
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

    /// Now playing and volume, above the chat. Empty when Windows reports neither.
    pub(super) fn media_row(&self) -> Option<Element<'_, Message>> {
        let t = self.tokens();
        let np = &self.now_playing;
        if np.track.is_none() && np.volume.is_none() {
            return None;
        }
        let mut line = row![].spacing(4).align_y(Alignment::Center);
        match &np.track {
            Some(track) => {
                line = line.push(
                    column![
                        text(track.title.as_str())
                            .size(13)
                            .font(MEDIUM)
                            .wrapping(text::Wrapping::None),
                        text(track.artist.as_str())
                            .size(11)
                            .color(t.muted_foreground)
                            .wrapping(text::Wrapping::None),
                    ]
                    .width(Length::Fill)
                    .clip(true),
                );
                let control = |icon, word, tip, enabled: bool, c| {
                    self.small_button_maybe(icon, word, tip, enabled.then_some(Message::Media(c)))
                };
                line = line
                    .push(control(
                        Icon::SkipBack,
                        "Prev",
                        "Previous",
                        track.can_previous,
                        MediaControl::Previous,
                    ))
                    .push(control(
                        if track.playing {
                            Icon::Pause
                        } else {
                            Icon::Play
                        },
                        if track.playing { "Pause" } else { "Play" },
                        if track.playing { "Pause" } else { "Play" },
                        track.can_toggle,
                        MediaControl::TogglePlay,
                    ))
                    .push(control(
                        Icon::SkipForward,
                        "Next",
                        "Next",
                        track.can_next,
                        MediaControl::Next,
                    ));
            }
            None => {
                line = line.push(
                    text("Nothing playing")
                        .size(12)
                        .color(t.muted_foreground)
                        .width(Length::Fill),
                );
            }
        }
        if let Some((level, muted)) = np.volume {
            line = line
                .push(Space::new().width(6))
                .push(self.small_button_maybe(
                    if muted { Icon::VolumeX } else { Icon::Volume },
                    if muted { "Unmute" } else { "Mute" },
                    if muted { "Unmute" } else { "Mute" },
                    Some(Message::Media(MediaControl::ToggleMute)),
                ))
                .push(
                    slider(0.0..=1.0, level, |v| {
                        Message::Media(MediaControl::SetVolume(v))
                    })
                    .step(0.02_f32)
                    .width(90),
                );
        }
        Some(line.into())
    }
}
