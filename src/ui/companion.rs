//! The companion in the app: Today (day plan, habits, focus), Tasks and Notes pages, the
//! notch's quick commands, reminder peeks and the focus timer.
//!
//! Reminders are event-driven: one sleep runs until the next reminder is due (at most
//! `RECHECK` so a sleeping PC that wakes late still fires promptly), never a poll loop.

use super::{Island, Message, field, live::Notice};
use crate::{
    icons::Icon,
    platform,
    style::{self, MEDIUM, Variant},
};
use bloop::companion::{self, Change, Command, Data, Task as Todo};
use iced::{
    Alignment, Element, Length, Task,
    widget::{Space, checkbox, column, row, text},
};
use std::path::PathBuf;
use std::time::Duration;

/// Longest single sleep before re-checking the next reminder.
const RECHECK: Duration = Duration::from_secs(15 * 60);
/// Snooze length offered on a fired reminder.
const SNOOZE: i64 = 10 * 60;

#[derive(Debug, Clone)]
pub enum Action {
    Loaded(Result<Data, String>),
    Apply(Change),
    ReminderTimer(u64),
    FocusTimer(u64),
    TaskInput(String),
    DueInput(String),
    AddTask,
    NoteInput(String),
    AddNote,
    EditNote(i64),
    CancelNote,
    HabitInput(String),
    AddHabit,
    StartFocus(u64),
    StopFocus,
}

/// Companion state kept on `Island`.
#[derive(Debug, Default)]
pub struct State {
    pub data: Data,
    pub error: String,
    pub notice: String,
    reminder_gen: u64,
    focus_gen: u64,
    /// Unix seconds the running focus session ends.
    pub focus_until: Option<i64>,
    /// The local midnight of the day `data` was loaded for: habits' "done today" and streaks
    /// belong to that day, so a new day reloads them.
    pub(super) loaded_day: Option<i64>,
    /// Changes and reloads run one at a time, in order, so an older snapshot can never land
    /// after a newer one. `None` is a reload.
    queue: std::collections::VecDeque<Option<Change>>,
    /// A change or load is running; its `Loaded` starts the next one.
    pub(super) running: bool,
    pub task_input: String,
    pub due_input: String,
    pub note_input: String,
    pub note_editing: Option<i64>,
    pub habit_input: String,
}

fn now() -> i64 {
    bloop::model::unix_seconds()
}

fn offset() -> i64 {
    platform::utc_offset_secs()
}

fn db(path: Option<&PathBuf>) -> Result<PathBuf, String> {
    path.cloned()
        .ok_or_else(|| "Storage is unavailable, so the companion can't save.".to_owned())
}

/// Loads the companion data (startup).
pub fn load(path: Option<PathBuf>) -> Task<Message> {
    Task::perform(
        async move {
            let path = db(path.as_ref())?;
            tokio::task::spawn_blocking(move || companion::load(&path, now(), offset()))
                .await
                .map_err(|e| e.to_string())?
        },
        |result| Message::Companion(Action::Loaded(result)),
    )
}

impl Island {
    /// No companion change or reload is running or queued (quitting waits for this).
    pub(super) fn companion_idle(&self) -> bool {
        !self.companion.running && self.companion.queue.is_empty()
    }

    /// The data was loaded on an earlier local day.
    fn companion_is_stale(&self) -> bool {
        self.companion
            .loaded_day
            .is_some_and(|day| day != companion::day_start(now(), offset()))
    }

    /// Reloads the companion data if the local day changed since it was loaded (bloop left
    /// running overnight), so habits and streaks belong to today.
    pub(super) fn refresh_companion_day(&mut self) -> Task<Message> {
        if self.companion_is_stale() {
            // Not stale again until this load lands.
            self.companion.loaded_day = None;
            return self.companion_enqueue(None);
        }
        Task::none()
    }

    fn companion_apply(&mut self, change: Change) -> Task<Message> {
        self.companion_enqueue(Some(change))
    }

    /// Queues a change (or, with `None`, a reload) and starts it if nothing is running.
    pub(super) fn companion_enqueue(&mut self, op: Option<Change>) -> Task<Message> {
        self.companion.queue.push_back(op);
        self.companion_next()
    }

    fn companion_next(&mut self) -> Task<Message> {
        if self.companion.running {
            return Task::none();
        }
        let Some(op) = self.companion.queue.pop_front() else {
            return Task::none();
        };
        self.companion.running = true;
        let Some(change) = op else {
            return load(self.db_path.clone());
        };
        let path = self.db_path.clone();
        Task::perform(
            async move {
                let path = db(path.as_ref())?;
                tokio::task::spawn_blocking(move || {
                    companion::apply(&path, change, now(), offset())
                })
                .await
                .map_err(|e| e.to_string())?
            },
            |result| Message::Companion(Action::Loaded(result)),
        )
    }

    fn companion_loaded(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::Loaded(Ok(data)) => {
                let c = &mut self.companion;
                c.data = data;
                c.loaded_day = Some(companion::day_start(now(), offset()));
                c.error.clear();
                // Reminders that came due while bloop wasn't running fire now.
                self.update(Message::Companion(Action::ReminderTimer(
                    self.companion.reminder_gen,
                )))
            }
            Action::Loaded(Err(error)) => {
                self.companion.error = error;
                Task::none()
            }
            _ => Task::none(),
        }
    }

    /// Restarts the reminder sleep for the earliest reminder not yet shown.
    fn schedule_reminder(&mut self) -> Task<Message> {
        self.companion.reminder_gen += 1;
        let generation = self.companion.reminder_gen;
        let Some(due) = self.companion.data.next_reminder().and_then(|t| t.due) else {
            return Task::none();
        };
        let wait = Duration::from_secs(due.saturating_sub(now()).max(0) as u64).min(RECHECK);
        Task::perform(async move { tokio::time::sleep(wait).await }, move |()| {
            Message::Companion(Action::ReminderTimer(generation))
        })
    }

    /// Runs a notch quick command instead of sending it to the model.
    pub(super) fn run_command(&mut self, command: Command) -> Task<Message> {
        let (change, said) = match command {
            Command::Remind { text, due } => (
                Change::AddTask {
                    text,
                    due: Some(due),
                },
                format!("Reminder set for {}", companion::when(due, now(), offset())),
            ),
            Command::Todo(text) => (
                Change::AddTask { text, due: None },
                "Added to your to-dos".to_owned(),
            ),
            Command::Note(text) => (Change::AddNote(text), "Note saved".to_owned()),
            Command::Focus(length) => {
                return self.update(Message::Companion(Action::StartFocus(length.as_secs())));
            }
        };
        self.status = said.clone();
        let save = self.companion_apply(change);
        let peek = self.notify(Notice::Done, said);
        Task::batch([save, peek])
    }

    pub(super) fn companion_action(&mut self, action: Action) -> Task<Message> {
        // A habit ticked on yesterday's data would record today instead: reload first.
        if matches!(action, Action::Apply(Change::ToggleHabit(_))) && self.companion_is_stale() {
            return self.refresh_companion_day();
        }
        if let Action::Loaded(_) = action {
            // The running change or load finished: the next queued one may start.
            self.companion.running = false;
            let next = self.companion_next();
            if self.quitting {
                // Every accepted change is saved before bloop exits.
                return if self.idle_storage() {
                    Task::batch([next, self.drained()])
                } else {
                    next
                };
            }
            let this = self.companion_loaded(action);
            // An update install waiting for storage to settle continues once it has.
            let resume = if self.install_after_save && self.idle_storage() {
                self.drained()
            } else {
                Task::none()
            };
            return Task::batch([this, next, resume]);
        }
        let c = &mut self.companion;
        match action {
            // Handled above.
            Action::Loaded(_) => {}
            Action::Apply(change) => return self.companion_apply(change),
            Action::ReminderTimer(generation) => {
                if generation != c.reminder_gen {
                    return Task::none();
                }
                let due: Vec<&Todo> = c.data.due_reminders(now());
                if due.is_empty() {
                    return self.schedule_reminder();
                }
                let ids: Vec<i64> = due.iter().map(|t| t.id).collect();
                let message = match due.as_slice() {
                    [one] => format!("Reminder: {}", one.text),
                    [first, rest @ ..] => {
                        format!("Reminder: {} (+{} more)", first.text, rest.len())
                    }
                    [] => unreachable!(),
                };
                c.notice = message.clone();
                // Mark first so a reload can't fire them twice; the reload reschedules.
                c.reminder_gen += 1;
                let save = self.companion_apply(Change::MarkFired(ids));
                let peek = self.notify(Notice::Reminder, message);
                return Task::batch([save, peek]);
            }
            Action::FocusTimer(generation) => {
                if generation != c.focus_gen {
                    return Task::none();
                }
                let Some(until) = c.focus_until else {
                    return Task::none();
                };
                let left = until - now();
                if left > 0 {
                    return focus_sleep(generation, left);
                }
                c.focus_until = None;
                c.notice = "Focus session done. Take a break.".into();
                return self.notify(Notice::Focus, "Focus done. Take a break!".into());
            }
            Action::TaskInput(v) => c.task_input = v,
            Action::DueInput(v) => c.due_input = v,
            Action::AddTask => {
                let due_text = c.due_input.trim();
                let due = if due_text.is_empty() {
                    None
                } else {
                    match companion::parse_due(due_text, now(), offset()) {
                        Some(due) => Some(due),
                        None => {
                            c.error = "Try a time like 6pm, 18:30, in 20m or tomorrow 9am.".into();
                            return Task::none();
                        }
                    }
                };
                if let Err(error) = companion::validate_text(&c.task_input) {
                    c.error = error;
                    return Task::none();
                }
                let text = std::mem::take(&mut c.task_input);
                c.due_input.clear();
                return self.companion_apply(Change::AddTask { text, due });
            }
            Action::NoteInput(v) => c.note_input = v,
            Action::AddNote => {
                // Checked first: a rejected note keeps its draft (and its edit target).
                if let Err(error) = companion::validate_text(&c.note_input) {
                    c.error = error;
                    return Task::none();
                }
                let text = std::mem::take(&mut c.note_input);
                let change = match c.note_editing.take() {
                    Some(id) => Change::EditNote(id, text),
                    None => Change::AddNote(text),
                };
                return self.companion_apply(change);
            }
            Action::EditNote(id) => {
                if let Some(note) = c.data.notes.iter().find(|n| n.id == id) {
                    c.note_input = note.text.clone();
                    c.note_editing = Some(id);
                }
            }
            Action::CancelNote => {
                c.note_editing = None;
                c.note_input.clear();
            }
            Action::HabitInput(v) => c.habit_input = v,
            Action::AddHabit => {
                if let Err(error) = companion::validate_text(&c.habit_input) {
                    c.error = error;
                    return Task::none();
                }
                let name = std::mem::take(&mut c.habit_input);
                return self.companion_apply(Change::AddHabit(name));
            }
            Action::StartFocus(secs) => {
                let secs = secs.clamp(60, 4 * 3600) as i64;
                let until = now() + secs;
                c.focus_until = Some(until);
                c.focus_gen += 1;
                let said = format!("Focus until {}", companion::clock(until, offset()));
                self.status = said.clone();
                let generation = self.companion.focus_gen;
                let peek = self.notify(Notice::Focus, said);
                return Task::batch([peek, focus_sleep(generation, secs)]);
            }
            Action::StopFocus => {
                c.focus_until = None;
                c.focus_gen += 1;
            }
        }
        Task::none()
    }

    // ---- Pages ---------------------------------------------------------------------

    fn companion_banner(&self) -> Option<Element<'_, Message>> {
        let t = self.tokens();
        let c = &self.companion;
        if !c.error.is_empty() {
            return Some(text(&c.error).size(13).color(t.destructive).into());
        }
        (!c.notice.is_empty()).then(|| text(&c.notice).size(13).color(t.muted_foreground).into())
    }

    fn task_row<'a>(&'a self, task: &'a Todo, now: i64, offset: i64) -> Element<'a, Message> {
        let t = self.tokens();
        let id = task.id;
        let done = task.done;
        let mut line = row![
            self.glow(
                checkbox(task.done)
                    .label(task.text.as_str())
                    .text_size(14)
                    .on_toggle(move |on| Message::Companion(Action::Apply(Change::SetDone(id, on))))
                    .width(Length::Fill),
                style::RADIUS,
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        if let Some(due) = task.due {
            let color = if due < now && !done {
                t.destructive
            } else {
                t.muted_foreground
            };
            line = line.push(
                text(companion::when(due, now, offset))
                    .size(12)
                    .color(color),
            );
            if task.fired && !done {
                line = line.push(self.button("Snooze 10m", Variant::Ghost).on_press(
                    Message::Companion(Action::Apply(Change::Snooze(id, SNOOZE))),
                ));
            }
        }
        line.push(self.icon_action(
            Icon::Trash,
            "Delete",
            "Delete",
            Variant::Ghost,
            Some(Message::Companion(Action::Apply(Change::DeleteTask(id)))),
        ))
        .into()
    }

    pub(super) fn today_page(&self) -> Element<'_, Message> {
        let t = self.tokens();
        let (now, offset) = (now(), offset());
        let c = &self.companion;
        let plan = c.data.plan(now, offset);
        let mut page = column![].spacing(20);
        if let Some(banner) = self.companion_banner() {
            page = page.push(banner);
        }

        // Focus.
        let focus: Element<'_, Message> = match c.focus_until {
            Some(until) if until > now => row![
                text(format!(
                    "Focusing until {}",
                    companion::clock(until, offset)
                ))
                .size(14),
                Space::new().width(Length::Fill),
                self.button("Stop", Variant::Outline)
                    .on_press(Message::Companion(Action::StopFocus)),
            ]
            .align_y(Alignment::Center)
            .into(),
            _ => row![
                self.button("Focus 25 min", Variant::Primary)
                    .on_press(Message::Companion(Action::StartFocus(25 * 60))),
                self.button("50 min", Variant::Outline)
                    .on_press(Message::Companion(Action::StartFocus(50 * 60))),
                self.button("15 min", Variant::Outline)
                    .on_press(Message::Companion(Action::StartFocus(15 * 60))),
            ]
            .spacing(8)
            .into(),
        };
        page = page.push(field("Focus", focus));

        // Plan.
        let mut list = column![].spacing(6);
        if plan.overdue.is_empty() && plan.timed.is_empty() && plan.anytime.is_empty() {
            list = list.push(
                text(
                    "Nothing planned. Type \"remind me at 6 to â€¦\" or \"todo â€¦\" in the notch.",
                )
                .size(13)
                .color(t.muted_foreground),
            );
        }
        for task in plan.overdue.iter().chain(&plan.timed).chain(&plan.anytime) {
            list = list.push(self.task_row(task, now, offset));
        }
        page = page.push(field("Today", list));

        // Habits.
        let mut habits = column![].spacing(6);
        for habit in &c.data.habits {
            let id = habit.id;
            let streak = match habit.streak {
                0 => String::new(),
                1 => "1 day".into(),
                n => format!("{n} days"),
            };
            habits = habits.push(
                row![
                    self.glow(
                        checkbox(habit.done_today)
                            .label(habit.name.as_str())
                            .text_size(14)
                            .on_toggle(move |_| {
                                Message::Companion(Action::Apply(Change::ToggleHabit(id)))
                            })
                            .width(Length::Fill),
                        style::RADIUS,
                    ),
                    text(streak).size(12).color(t.muted_foreground),
                    self.icon_action(
                        Icon::Trash,
                        "Delete",
                        "Delete habit",
                        Variant::Ghost,
                        Some(Message::Companion(Action::Apply(Change::DeleteHabit(id)))),
                    ),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        habits = habits.push(
            row![
                self.input("New habit, e.g. Read 10 pages", &c.habit_input, |v| {
                    Message::Companion(Action::HabitInput(v))
                })
                .on_submit(Message::Companion(Action::AddHabit)),
                self.icon_action(
                    Icon::Plus,
                    "Add",
                    "Add habit",
                    Variant::Outline,
                    (!c.habit_input.trim().is_empty())
                        .then_some(Message::Companion(Action::AddHabit)),
                ),
            ]
            .spacing(8),
        );
        page.push(field("Habits", habits)).into()
    }

    pub(super) fn tasks_page(&self) -> Element<'_, Message> {
        let t = self.tokens();
        let (now, offset) = (now(), offset());
        let c = &self.companion;
        let can_add = !c.task_input.trim().is_empty();
        let add = Message::Companion(Action::AddTask);
        let mut page = column![
            row![
                self.input("New to-do", &c.task_input, |v| {
                    Message::Companion(Action::TaskInput(v))
                })
                .on_submit(add.clone())
                .width(Length::FillPortion(3)),
                self.input("When (optional): 6pm, in 20m", &c.due_input, |v| {
                    Message::Companion(Action::DueInput(v))
                })
                .on_submit(add.clone())
                .width(Length::FillPortion(2)),
                self.icon_action(
                    Icon::Plus,
                    "Add",
                    "Add to-do",
                    Variant::Primary,
                    can_add.then_some(add),
                ),
            ]
            .spacing(8),
            text("With a time, it reminds you: the notch slides out when it's due.")
                .size(12)
                .color(t.muted_foreground),
        ]
        .spacing(10);
        if let Some(banner) = self.companion_banner() {
            page = page.push(banner);
        }
        let open: Vec<&Todo> = c.data.tasks.iter().filter(|t| !t.done).collect();
        let done: Vec<&Todo> = c.data.tasks.iter().filter(|t| t.done).collect();
        let mut list = column![].spacing(6);
        if open.is_empty() {
            list = list.push(text("All clear.").size(13).color(t.muted_foreground));
        }
        for task in open {
            list = list.push(self.task_row(task, now, offset));
        }
        page = page.push(field("To do", list));
        if !done.is_empty() {
            let mut list = column![].spacing(6);
            for task in done {
                list = list.push(self.task_row(task, now, offset));
            }
            list = list.push(
                self.button("Clear done", Variant::Ghost)
                    .on_press(Message::Companion(Action::Apply(Change::ClearDone))),
            );
            page = page.push(field("Done", list));
        }
        page.into()
    }

    pub(super) fn notes_page(&self) -> Element<'_, Message> {
        let t = self.tokens();
        let (now, offset) = (now(), offset());
        let c = &self.companion;
        let editing = c.note_editing.is_some();
        let save = Message::Companion(Action::AddNote);
        let mut actions = row![self.icon_action(
            if editing { Icon::Check } else { Icon::Plus },
            if editing { "Save" } else { "Add" },
            if editing { "Save note" } else { "Add note" },
            Variant::Primary,
            (!c.note_input.trim().is_empty()).then_some(save.clone()),
        )]
        .spacing(8);
        if editing {
            actions = actions.push(self.icon_action(
                Icon::X,
                "Cancel",
                "Cancel editing",
                Variant::Ghost,
                Some(Message::Companion(Action::CancelNote)),
            ));
        }
        let mut page = column![
            row![
                self.input(
                    if editing { "Edit note" } else { "New note" },
                    &c.note_input,
                    |v| Message::Companion(Action::NoteInput(v)),
                )
                .on_submit(save),
                actions,
            ]
            .spacing(8),
            text("Tip: type \"note â€¦\" in the notch to jot one down without opening this page.")
                .size(12)
                .color(t.muted_foreground),
        ]
        .spacing(10);
        if let Some(banner) = self.companion_banner() {
            page = page.push(banner);
        }
        if c.data.notes.is_empty() {
            page = page.push(text("No notes yet.").size(13).color(t.muted_foreground));
        }
        for note in &c.data.notes {
            let id = note.id;
            page = page.push(
                column![
                    row![
                        text(note.text.as_str()).size(14).width(Length::Fill),
                        self.icon_action(
                            Icon::Pencil,
                            "Edit",
                            "Edit note",
                            Variant::Ghost,
                            Some(Message::Companion(Action::EditNote(id))),
                        ),
                        self.icon_action(
                            Icon::Trash,
                            "Delete",
                            "Delete note",
                            Variant::Ghost,
                            Some(Message::Companion(Action::Apply(Change::DeleteNote(id)))),
                        ),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                    text(companion::when(note.updated, now, offset))
                        .size(11)
                        .font(MEDIUM)
                        .color(t.muted_foreground),
                ]
                .spacing(2),
            );
        }
        page.into()
    }
}

fn focus_sleep(generation: u64, secs: i64) -> Task<Message> {
    let wait = Duration::from_secs(secs.max(1) as u64).min(RECHECK);
    Task::perform(async move { tokio::time::sleep(wait).await }, move |()| {
        Message::Companion(Action::FocusTimer(generation))
    })
}
