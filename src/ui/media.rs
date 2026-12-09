//! The notch's audio controls: what's playing (any app that reports to Windows' media
//! overlay: Spotify, browsers, …) with previous / play-pause / next, and the speakers'
//! volume. Updates arrive as platform events; nothing here polls.

use super::{
    Island, Message,
    live::{Bars, eq_heights},
};
use crate::{
    icons::{self, Icon},
    platform::MediaControl,
    style::{self, MEDIUM, Variant},
};
use iced::{
    Alignment, Element, Length, Task, Theme,
    widget::{button, canvas, column, container, row, slider, text},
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

    /// Now playing and volume, above the chat, as a card: an artwork tile (a live
    /// equalizer while music plays), the track, transport buttons and a volume row.
    /// `None` when Windows reports neither a track nor speakers.
    pub(super) fn media_row(&self) -> Option<Element<'_, Message>> {
        let t = self.tokens();
        let np = &self.now_playing;
        if np.track.is_none() && np.volume.is_none() {
            return None;
        }
        let mut card = column![].spacing(10);
        if let Some(track) = &np.track {
            // A still equalizer: animating the open panel would rebuild the chat 30 times a
            // second (see `live_animating`).
            let art = container(
                canvas(Bars {
                    heights: eq_heights(0.0, 4, false),
                    color: t.primary_foreground,
                })
                .width(22)
                .height(20),
            )
            .center(40)
            .style(move |_: &Theme| container::Style {
                background: Some(t.primary.into()),
                border: iced::Border {
                    radius: 10.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            });
            let control = |icon: Icon, word, tip, enabled: bool, c, size: f32| {
                let label: Element<'_, Message> = if self.icons_ready {
                    text(icon.codepoint().to_string())
                        .font(icons::FONT)
                        .size(size)
                        .into()
                } else {
                    text(word).size(12).into()
                };
                let button = button(container(label).center(size + 14.0))
                    .padding(0)
                    .style(style::btn(t, Variant::Ghost))
                    .on_press_maybe(enabled.then_some(Message::Media(c)));
                self.tip(button, tip)
            };
            let (play_icon, play_word) = if track.playing {
                (Icon::Pause, "Pause")
            } else {
                (Icon::Play, "Play")
            };
            card = card.push(
                row![
                    art,
                    column![
                        text(track.title.as_str())
                            .size(14)
                            .font(MEDIUM)
                            .wrapping(text::Wrapping::None),
                        text(track.artist.as_str())
                            .size(12)
                            .color(t.muted_foreground)
                            .wrapping(text::Wrapping::None),
                    ]
                    .spacing(2)
                    .width(Length::Fill)
                    .clip(true),
                    control(
                        Icon::SkipBack,
                        "Prev",
                        "Previous",
                        track.can_previous,
                        MediaControl::Previous,
                        15.0,
                    ),
                    control(
                        play_icon,
                        play_word,
                        play_word,
                        track.can_toggle,
                        MediaControl::TogglePlay,
                        20.0,
                    ),
                    control(
                        Icon::SkipForward,
                        "Next",
                        "Next",
                        track.can_next,
                        MediaControl::Next,
                        15.0,
                    ),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            );
        }
        if let Some((level, muted)) = np.volume {
            card = card.push(
                row![
                    self.small_button_maybe(
                        if muted { Icon::VolumeX } else { Icon::Volume },
                        if muted { "Unmute" } else { "Mute" },
                        if muted { "Unmute" } else { "Mute" },
                        Some(Message::Media(MediaControl::ToggleMute)),
                    ),
                    slider(0.0..=1.0, level, |v| {
                        Message::Media(MediaControl::SetVolume(v))
                    })
                    .step(0.02_f32)
                    .width(Length::Fill),
                    text(if muted {
                        "Muted".to_owned()
                    } else {
                        format!("{:.0}%", level * 100.0)
                    })
                    .size(11)
                    .color(t.muted_foreground)
                    .width(40)
                    .align_x(iced::alignment::Horizontal::Right),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        Some(
            container(card)
                .padding([12, 14])
                .width(Length::Fill)
                .style(style::tile(
                    style::notch_surface(self.light()),
                    super::slides::TILE_RADIUS,
                ))
                .into(),
        )
    }

    /// The Music slide: large artwork and track, centred transport, then the volume.
    /// `None` when Windows reports neither a track nor speakers.
    pub(super) fn music_card(&self) -> Option<Element<'_, Message>> {
        let t = self.tokens();
        let np = &self.now_playing;
        if np.track.is_none() && np.volume.is_none() {
            return None;
        }
        let mut card = column![].spacing(12);
        if let Some(track) = &np.track {
            let art = container(
                canvas(Bars {
                    heights: eq_heights(0.0, 4, false),
                    color: t.primary_foreground,
                })
                .width(30)
                .height(26),
            )
            .center(60)
            .style(move |_: &Theme| container::Style {
                background: Some(t.primary.into()),
                border: iced::Border {
                    radius: 16.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            });
            let control = |icon: Icon, word, enabled: bool, c, size: f32| {
                let label: Element<'_, Message> = if self.icons_ready {
                    text(icon.codepoint().to_string())
                        .font(icons::FONT)
                        .size(size)
                        .into()
                } else {
                    text(word).size(12).into()
                };
                self.glow(
                    button(container(label).center(size + 18.0))
                        .padding(0)
                        .style(style::btn_calm(t, Variant::Ghost, 999.0))
                        .on_press_maybe(enabled.then_some(Message::Media(c))),
                    999.0,
                )
            };
            let (play_icon, play_word) = if track.playing {
                (Icon::Pause, "Pause")
            } else {
                (Icon::Play, "Play")
            };
            card = card.push(
                row![
                    art,
                    column![
                        text(track.title.as_str())
                            .size(15)
                            .font(MEDIUM)
                            .wrapping(text::Wrapping::None),
                        text(track.artist.as_str())
                            .size(12)
                            .color(t.muted_foreground)
                            .wrapping(text::Wrapping::None),
                    ]
                    .spacing(3)
                    .width(Length::Fill)
                    .clip(true),
                    row![
                        control(
                            Icon::SkipBack,
                            "Prev",
                            track.can_previous,
                            MediaControl::Previous,
                            18.0
                        ),
                        control(
                            play_icon,
                            play_word,
                            track.can_toggle,
                            MediaControl::TogglePlay,
                            26.0
                        ),
                        control(
                            Icon::SkipForward,
                            "Next",
                            track.can_next,
                            MediaControl::Next,
                            18.0
                        ),
                    ]
                    .spacing(2)
                    .align_y(Alignment::Center),
                ]
                .spacing(14)
                .align_y(Alignment::Center),
            );
        }
        if let Some((level, muted)) = np.volume {
            card = card.push(
                row![
                    self.small_button_maybe(
                        if muted { Icon::VolumeX } else { Icon::Volume },
                        if muted { "Unmute" } else { "Mute" },
                        if muted { "Unmute" } else { "Mute" },
                        Some(Message::Media(MediaControl::ToggleMute)),
                    ),
                    slider(0.0..=1.0, level, |v| {
                        Message::Media(MediaControl::SetVolume(v))
                    })
                    .step(0.02_f32)
                    .width(Length::Fill),
                    text(if muted {
                        "Muted".to_owned()
                    } else {
                        format!("{:.0}%", level * 100.0)
                    })
                    .size(11)
                    .color(t.muted_foreground)
                    .width(40)
                    .align_x(iced::alignment::Horizontal::Right),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        Some(
            container(card)
                .padding(16)
                .width(Length::Fill)
                .height(Length::Fill)
                .center_y(Length::Fill)
                .style(style::tile(
                    style::notch_surface(self.light()),
                    super::slides::TILE_RADIUS,
                ))
                .into(),
        )
    }
}
