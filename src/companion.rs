//! The companion: to-dos and reminders, notes, habits and the day plan, kept in bloop's
//! SQLite file. No GUI code and no OS calls: callers pass the current time and the local
//! UTC offset (from `platform`), so everything here is testable with fixed clocks.
//!
//! Quick commands typed in the notch ("remind me at 6 to call Sam", "todo buy milk",
//! "note …") are parsed here, locally. They never reach a model.

use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;
use std::time::Duration;

/// Longest task, habit or note text kept.
pub const MAX_TEXT: usize = 4096;
const DAY: i64 = 86_400;

/// A to-do; with a due time it is also a reminder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub id: i64,
    pub text: String,
    /// Unix seconds.
    pub due: Option<i64>,
    pub done: bool,
    /// The reminder has been shown.
    pub fired: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub id: i64,
    pub text: String,
    /// Unix seconds.
    pub updated: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Habit {
    pub id: i64,
    pub name: String,
    /// Checked off today (local day).
    pub done_today: bool,
    /// Consecutive local days checked off, ending today or yesterday.
    pub streak: u32,
}

/// Everything the companion pages show, loaded in one read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Data {
    pub tasks: Vec<Task>,
    pub notes: Vec<Note>,
    pub habits: Vec<Habit>,
}

impl Data {
    /// The earliest reminder not yet shown.
    pub fn next_reminder(&self) -> Option<&Task> {
        self.tasks
            .iter()
            .filter(|t| !t.done && !t.fired && t.due.is_some())
            .min_by_key(|t| t.due)
    }

    /// Reminders due at `now` or earlier that haven't been shown.
    pub fn due_reminders(&self, now: i64) -> Vec<&Task> {
        self.tasks
            .iter()
            .filter(|t| !t.done && !t.fired && t.due.is_some_and(|d| d <= now))
            .collect()
    }

    /// Today's plan: timed items for the local day in time order, then undated open to-dos.
    /// Overdue open items come first so they aren't lost.
    pub fn plan(&self, now: i64, offset: i64) -> Plan<'_> {
        let start = day_start(now, offset);
        let end = start + DAY;
        let mut overdue: Vec<&Task> = Vec::new();
        let mut timed: Vec<&Task> = Vec::new();
        let mut anytime: Vec<&Task> = Vec::new();
        for task in &self.tasks {
            match task.due {
                Some(due) if due < start && !task.done => overdue.push(task),
                Some(due) if (start..end).contains(&due) => timed.push(task),
                None if !task.done => anytime.push(task),
                _ => {}
            }
        }
        overdue.sort_by_key(|t| t.due);
        timed.sort_by_key(|t| t.due);
        Plan {
            overdue,
            timed,
            anytime,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Plan<'a> {
    pub overdue: Vec<&'a Task>,
    pub timed: Vec<&'a Task>,
    pub anytime: Vec<&'a Task>,
}

/// A notch command understood without a model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Remind {
        text: String,
        due: i64,
    },
    Todo(String),
    Note(String),
    /// Start a focus session of this length.
    Focus(Duration),
}

/// Parses a quick command. `now` is unix seconds, `offset` the local UTC offset in seconds.
/// Anything that isn't clearly a command returns `None` and goes to the model as usual.
pub fn parse_command(input: &str, now: i64, offset: i64) -> Option<Command> {
    let trimmed = input.trim();
    let lower = trimmed.to_lowercase();
    // Byte offsets in `lower` match `trimmed` for ASCII prefixes; strip by length.
    let rest_after = |prefix: &str| -> Option<String> {
        let rest = strip_prefix_ascii(trimmed, prefix)?;
        if !rest.starts_with([':', ' ', '-']) {
            return None;
        }
        let rest = rest.trim_start_matches([':', ' ', '-']).trim();
        (!rest.is_empty()).then(|| clip(rest))
    };
    // A question is always chat, whatever it starts with.
    if trimmed.ends_with('?') {
        return None;
    }
    for prefix in ["todo", "to-do", "add task"] {
        if let Some(rest) = rest_after(prefix) {
            return Some(Command::Todo(rest));
        }
    }
    for prefix in ["note", "jot down", "jot"] {
        if let Some(rest) = rest_after(prefix) {
            return Some(Command::Note(rest));
        }
    }
    if let Some(rest) = lower.strip_prefix("focus") {
        let rest = rest.trim();
        if rest.is_empty() || rest == "mode" {
            return Some(Command::Focus(Duration::from_secs(25 * 60)));
        }
        let rest = rest.trim_start_matches("for").trim();
        if let Some(secs) = parse_span(rest) {
            return Some(Command::Focus(Duration::from_secs(secs as u64)));
        }
        return None;
    }
    let original = strip_prefix_ascii(trimmed, "remind me")?;
    parse_reminder(original, now, offset)
}

/// `text` without `prefix` when it starts with it, ignoring ASCII case.
fn strip_prefix_ascii<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

fn clip(text: &str) -> String {
    let mut end = text.len().min(MAX_TEXT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// `original` is the text after "remind me", in its original case.
fn parse_reminder(original: &str, now: i64, offset: i64) -> Option<Command> {
    // Accept "remind me to X at 6", "remind me at 6 to X", "remind me in 20 minutes to X",
    // "remind me tomorrow at 9am to X".
    if !original.is_empty() && !original.starts_with(char::is_whitespace) {
        return None;
    }
    let (owords, lowered) = merge_meridiem(original.split_whitespace().collect());
    let owords: Vec<&str> = owords.iter().map(String::as_str).collect();
    let words: Vec<&str> = lowered.iter().map(String::as_str).collect();
    // Find where the time phrase starts and ends.
    let mut best: Option<(usize, usize, i64)> = None;
    for start in 0..words.len() {
        for end in (start + 1..=words.len().min(start + 4)).rev() {
            if let Some(due) = parse_when(&words[start..end], now, offset) {
                best = Some((start, end, due));
                break;
            }
        }
        if best.is_some() {
            break;
        }
    }
    let (start, end, due) = best?;
    let mut text: Vec<&str> = owords[..start].to_vec();
    text.extend_from_slice(&owords[end..]);
    let mut text = text.join(" ");
    for lead in ["to ", "that ", "about ", "of "] {
        if let Some(rest) = strip_prefix_ascii(&text, lead) {
            text = rest.to_owned();
            break;
        }
    }
    let text = text.trim().trim_end_matches(['.', '!']).trim();
    (!text.is_empty()).then(|| Command::Remind {
        text: clip(text),
        due,
    })
}

/// Words in their original case and lowercased (word by word, so the two lists line up
/// whatever lowercasing does to lengths), with a separate `am`/`pm`/`a.m.`/`p.m.` joined onto
/// the clock before it: speech-to-text writes "6:30 p.m.", people type "6 pm".
fn merge_meridiem(words: Vec<&str>) -> (Vec<String>, Vec<String>) {
    let mut original: Vec<String> = Vec::with_capacity(words.len());
    let mut lowered: Vec<String> = Vec::with_capacity(words.len());
    for word in words {
        let lower = word.to_lowercase();
        let bare: String = lower.chars().filter(|c| c.is_ascii_alphabetic()).collect();
        let follows_clock = lowered
            .last()
            .is_some_and(|prev| prev.starts_with(|c: char| c.is_ascii_digit()));
        if follows_clock
            && (bare == "am" || bare == "pm")
            && lower.trim_end_matches(['.', ',', '!']).replace('.', "") == bare
        {
            let prev = lowered.last_mut().expect("checked above");
            *prev = format!("{}{bare}", prev.trim_end_matches(['.', ',']));
            let prev = original.last_mut().expect("same length");
            *prev = format!("{}{bare}", prev.trim_end_matches(['.', ',']));
            continue;
        }
        original.push(word.to_owned());
        lowered.push(lower);
    }
    (original, lowered)
}

/// A due time typed in a field: `6pm`, `at 6`, `in 20m`, `tomorrow at 9`, `tonight`.
pub fn parse_due(text: &str, now: i64, offset: i64) -> Option<i64> {
    let (_, lowered) = merge_meridiem(text.split_whitespace().collect());
    let words: Vec<&str> = lowered.iter().map(String::as_str).collect();
    parse_when(&words, now, offset)
        .or_else(|| match words.as_slice() {
            [clock] => parse_when(&["at", clock], now, offset),
            ["tomorrow", clock] => parse_when(&["tomorrow", "at", clock], now, offset),
            _ => None,
        })
        .or_else(|| parse_span(&words.join(" ")).map(|secs| now + secs))
}

/// A time phrase: `in 20 minutes`, `in 2h`, `at 6`, `at 6:30pm`, `tomorrow at 9`, `tonight`.
fn parse_when(words: &[&str], now: i64, offset: i64) -> Option<i64> {
    let local_now = now + offset;
    let today = local_now.div_euclid(DAY) * DAY;
    match words {
        ["in", amount @ ..] if !amount.is_empty() => {
            parse_span(&amount.join(" ")).map(|secs| now + secs)
        }
        ["at", clock] => {
            let (h, m, meridiem) = parse_clock(clock)?;
            Some(next_at(today, local_now, h, m, meridiem) - offset)
        }
        ["tomorrow", "at", clock] | ["at", clock, "tomorrow"] => {
            let (h, m, meridiem) = parse_clock(clock)?;
            let h = resolve_hour(h, meridiem);
            Some(today + DAY + h * 3600 + m * 60 - offset)
        }
        ["tomorrow"] => Some(today + DAY + 9 * 3600 - offset),
        ["tonight"] => {
            let at = today + 20 * 3600;
            (at > local_now).then_some(at - offset)
        }
        _ => None,
    }
}

/// `20 minutes`, `20 min`, `20m`, `2 hours`, `2h`, `90s`, `an hour`, `half an hour`.
fn parse_span(text: &str) -> Option<i64> {
    let text = text.trim();
    match text {
        "an hour" | "a hour" | "1 hour" => return Some(3600),
        "half an hour" => return Some(1800),
        "a minute" => return Some(60),
        _ => {}
    }
    let split = text.find(|c: char| !c.is_ascii_digit())?;
    let (num, unit) = text.split_at(split);
    let n: i64 = num.parse().ok()?;
    let unit = unit.trim();
    let scale = match unit {
        "s" | "sec" | "secs" | "second" | "seconds" => 1,
        "m" | "min" | "mins" | "minute" | "minutes" => 60,
        "h" | "hr" | "hrs" | "hour" | "hours" => 3600,
        "d" | "day" | "days" => DAY,
        _ => return None,
    };
    (n > 0 && n <= 366).then_some(n * scale)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Meridiem {
    Am,
    Pm,
    None,
}

/// `6`, `6pm`, `6:30`, `18:30`, `6.30am`.
fn parse_clock(word: &str) -> Option<(i64, i64, Meridiem)> {
    let word = word.trim_end_matches(['.', ',', '!']);
    let (digits, meridiem) = if let Some(d) = word.strip_suffix("am") {
        (d, Meridiem::Am)
    } else if let Some(d) = word.strip_suffix("pm") {
        (d, Meridiem::Pm)
    } else {
        (word, Meridiem::None)
    };
    let (h, m) = match digits.split_once([':', '.']) {
        Some((h, m)) if m.len() == 2 => (h.parse().ok()?, m.parse().ok()?),
        Some(_) => return None,
        // "630pm" (how speech-to-text often writes 6:30 p.m.); only with am/pm, so a bare
        // "1830" or a year isn't read as a time.
        // ASCII digits only: `split_at` below cuts by byte, and a full-width digit would
        // split a character.
        None if meridiem != Meridiem::None
            && (3..=4).contains(&digits.len())
            && digits.bytes().all(|b| b.is_ascii_digit()) =>
        {
            let (h, m) = digits.split_at(digits.len() - 2);
            (h.parse().ok()?, m.parse().ok()?)
        }
        None => (digits.parse().ok()?, 0),
    };
    let valid_hour = match meridiem {
        Meridiem::None => (0..=23).contains(&h),
        _ => (1..=12).contains(&h),
    };
    (valid_hour && (0..=59).contains(&m)).then_some((h, m, meridiem))
}

fn resolve_hour(h: i64, meridiem: Meridiem) -> i64 {
    match meridiem {
        Meridiem::Am => h % 12,
        Meridiem::Pm => h % 12 + 12,
        Meridiem::None => h,
    }
}

/// The next local time matching the clock. A bare `6` means whichever of 6:00 and 18:00
/// comes next, so "remind me at 6" in the afternoon means this evening.
fn next_at(today: i64, local_now: i64, h: i64, m: i64, meridiem: Meridiem) -> i64 {
    let candidates: Vec<i64> = if meridiem == Meridiem::None && (1..=11).contains(&h) {
        vec![h, h + 12]
    } else {
        vec![resolve_hour(h, meridiem)]
    };
    (0..2)
        .flat_map(|day| {
            candidates
                .iter()
                .map(move |&h| today + day * DAY + h * 3600 + m * 60)
        })
        .find(|&at| at > local_now)
        .unwrap_or(today + DAY + candidates[0] * 3600 + m * 60)
}

/// Unix seconds of the local midnight starting the day that holds `now`.
pub fn day_start(now: i64, offset: i64) -> i64 {
    (now + offset).div_euclid(DAY) * DAY - offset
}

/// Local day number (days since 1970-01-01, local).
fn local_day(at: i64, offset: i64) -> i64 {
    (at + offset).div_euclid(DAY)
}

/// `6:30 PM`, local.
pub fn clock(at: i64, offset: i64) -> String {
    let secs = (at + offset).rem_euclid(DAY);
    let (h, m) = (secs / 3600, secs % 3600 / 60);
    let (h12, suffix) = match h {
        0 => (12, "AM"),
        1..=11 => (h, "AM"),
        12 => (12, "PM"),
        _ => (h - 12, "PM"),
    };
    format!("{h12}:{m:02} {suffix}")
}

/// `6:30 PM`, `Tomorrow 9:00 AM`, `Yesterday 6:00 PM`, or `Mon 3 Dec 9:00 AM`.
pub fn when(at: i64, now: i64, offset: i64) -> String {
    let days = local_day(at, offset) - local_day(now, offset);
    let time = clock(at, offset);
    match days {
        0 => time,
        1 => format!("Tomorrow {time}"),
        -1 => format!("Yesterday {time}"),
        _ => {
            let (_, month, day) = civil(local_day(at, offset));
            const MONTHS: [&str; 12] = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ];
            const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
            let weekday = WEEKDAYS[local_day(at, offset).rem_euclid(7) as usize];
            format!("{weekday} {day} {} {time}", MONTHS[month as usize - 1])
        }
    }
}

/// `Tuesday, 1 December`, local.
pub fn long_date(at: i64, offset: i64) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    const WEEKDAYS: [&str; 7] = [
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
    ];
    let local = local_day(at, offset);
    let (_, month, day) = civil(local);
    format!(
        "{}, {day} {}",
        WEEKDAYS[local.rem_euclid(7) as usize],
        MONTHS[month as usize - 1]
    )
}

/// Days since the epoch to (year, month, day).
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

// ---- Storage ------------------------------------------------------------------------

fn connect(path: &Path) -> Result<Connection, String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let connection = Connection::open(path).map_err(|e| e.to_string())?;
    connection
        .busy_timeout(Duration::from_secs(3))
        .map_err(|e| e.to_string())?;
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS tasks (
        id INTEGER PRIMARY KEY, text TEXT NOT NULL, due INTEGER,
        done INTEGER NOT NULL DEFAULT 0, fired INTEGER NOT NULL DEFAULT 0,
        created INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS tasks_due ON tasks(due);
    CREATE TABLE IF NOT EXISTS notes (
        id INTEGER PRIMARY KEY, text TEXT NOT NULL, updated INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS habits (
        id INTEGER PRIMARY KEY, name TEXT NOT NULL, created INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS habit_days (
        habit INTEGER NOT NULL REFERENCES habits(id) ON DELETE CASCADE,
        day INTEGER NOT NULL, PRIMARY KEY (habit, day)
    );",
        )
        .map_err(|e| e.to_string())?;
    connection
        .pragma_update(None, "foreign_keys", true)
        .map_err(|e| e.to_string())?;
    Ok(connection)
}

/// Whether `text` would be accepted as a to-do, note or habit (the UI checks before it
/// clears the input, so a rejected draft isn't lost).
pub fn validate_text(text: &str) -> Result<(), String> {
    checked(text).map(|_| ())
}

fn checked(text: &str) -> Result<&str, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Type something first.".into());
    }
    if text.len() > MAX_TEXT {
        return Err(format!("Keep it under {MAX_TEXT} bytes."));
    }
    Ok(text)
}

/// Loads everything the pages show.
pub fn load(path: &Path, now: i64, offset: i64) -> Result<Data, String> {
    let c = connect(path)?;
    let err = |e: rusqlite::Error| e.to_string();
    // Done to-dos older than a week drop out of the list (they stay in the file).
    let cutoff = now - 7 * DAY;
    let tasks = c
        .prepare(
            "SELECT id, text, due, done, fired FROM tasks
             WHERE done = 0 OR created >= ?1 OR due >= ?1
             ORDER BY done, due IS NULL, due, id",
        )
        .map_err(err)?
        .query_map([cutoff], |r| {
            Ok(Task {
                id: r.get(0)?,
                text: r.get(1)?,
                due: r.get(2)?,
                done: r.get(3)?,
                fired: r.get(4)?,
            })
        })
        .map_err(err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(err)?;
    let notes = c
        .prepare("SELECT id, text, updated FROM notes ORDER BY updated DESC, id DESC")
        .map_err(err)?
        .query_map([], |r| {
            Ok(Note {
                id: r.get(0)?,
                text: r.get(1)?,
                updated: r.get(2)?,
            })
        })
        .map_err(err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(err)?;
    let today = local_day(now, offset);
    let habit_rows: Vec<(i64, String)> = c
        .prepare("SELECT id, name FROM habits ORDER BY id")
        .map_err(err)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(err)?
        .collect::<Result<_, _>>()
        .map_err(err)?;
    let mut days = c
        .prepare("SELECT day FROM habit_days WHERE habit = ?1 ORDER BY day DESC LIMIT 400")
        .map_err(err)?;
    let mut habits = Vec::with_capacity(habit_rows.len());
    for (id, name) in habit_rows {
        let checked: Vec<i64> = days
            .query_map([id], |r| r.get(0))
            .map_err(err)?
            .collect::<Result<_, _>>()
            .map_err(err)?;
        let done_today = checked.first() == Some(&today);
        habits.push(Habit {
            id,
            name,
            done_today,
            streak: streak(&checked, today),
        });
    }
    Ok(Data {
        tasks,
        notes,
        habits,
    })
}

/// Run of consecutive days (newest first) ending today, or yesterday if today isn't done yet.
fn streak(days_desc: &[i64], today: i64) -> u32 {
    let mut expect = match days_desc.first() {
        Some(&d) if d == today || d == today - 1 => d,
        _ => return 0,
    };
    let mut n = 0;
    for &d in days_desc {
        if d != expect {
            break;
        }
        n += 1;
        expect -= 1;
    }
    n
}

/// One change from the UI. Applied with `apply`, which then reloads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    AddTask {
        text: String,
        due: Option<i64>,
    },
    SetDone(i64, bool),
    MarkFired(Vec<i64>),
    /// Remind again `secs` from now.
    Snooze(i64, i64),
    DeleteTask(i64),
    ClearDone,
    AddNote(String),
    EditNote(i64, String),
    DeleteNote(i64),
    AddHabit(String),
    ToggleHabit(i64),
    DeleteHabit(i64),
}

/// Applies a change and returns the fresh data.
pub fn apply(path: &Path, change: Change, now: i64, offset: i64) -> Result<Data, String> {
    let c = connect(path)?;
    let err = |e: rusqlite::Error| e.to_string();
    match change {
        Change::AddTask { text, due } => {
            c.execute(
                "INSERT INTO tasks (text, due, created) VALUES (?1, ?2, ?3)",
                params![checked(&text)?, due, now],
            )
            .map_err(err)?;
        }
        Change::SetDone(id, done) => {
            c.execute(
                "UPDATE tasks SET done = ?2 WHERE id = ?1",
                params![id, done],
            )
            .map_err(err)?;
        }
        Change::MarkFired(ids) => {
            for id in ids {
                c.execute("UPDATE tasks SET fired = 1 WHERE id = ?1", [id])
                    .map_err(err)?;
            }
        }
        Change::Snooze(id, secs) => {
            c.execute(
                "UPDATE tasks SET due = ?2, fired = 0 WHERE id = ?1",
                params![id, now + secs],
            )
            .map_err(err)?;
        }
        Change::DeleteTask(id) => {
            c.execute("DELETE FROM tasks WHERE id = ?1", [id])
                .map_err(err)?;
        }
        Change::ClearDone => {
            c.execute("DELETE FROM tasks WHERE done = 1", [])
                .map_err(err)?;
        }
        Change::AddNote(text) => {
            c.execute(
                "INSERT INTO notes (text, updated) VALUES (?1, ?2)",
                params![checked(&text)?, now],
            )
            .map_err(err)?;
        }
        Change::EditNote(id, text) => {
            c.execute(
                "UPDATE notes SET text = ?2, updated = ?3 WHERE id = ?1",
                params![id, checked(&text)?, now],
            )
            .map_err(err)?;
        }
        Change::DeleteNote(id) => {
            c.execute("DELETE FROM notes WHERE id = ?1", [id])
                .map_err(err)?;
        }
        Change::AddHabit(name) => {
            c.execute(
                "INSERT INTO habits (name, created) VALUES (?1, ?2)",
                params![checked(&name)?, now],
            )
            .map_err(err)?;
        }
        Change::ToggleHabit(id) => {
            let today = local_day(now, offset);
            let removed = c
                .execute(
                    "DELETE FROM habit_days WHERE habit = ?1 AND day = ?2",
                    params![id, today],
                )
                .map_err(err)?;
            if removed == 0 {
                c.execute(
                    "INSERT INTO habit_days (habit, day) VALUES (?1, ?2)",
                    params![id, today],
                )
                .map_err(err)?;
            }
        }
        Change::DeleteHabit(id) => {
            c.execute("DELETE FROM habits WHERE id = ?1", [id])
                .map_err(err)?;
        }
    }
    drop(c);
    load(path, now, offset)
}

/// The text of one task (for confirmations), if it still exists.
pub fn task_text(path: &Path, id: i64) -> Result<Option<String>, String> {
    connect(path)?
        .query_row("SELECT text FROM tasks WHERE id = ?1", [id], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-11-29 14:00 local in UTC+1: 13:00 UTC.
    const OFFSET: i64 = 3600;

    fn now() -> i64 {
        // 2026-11-29T13:00:00Z
        let days = 20_786; // days from 1970-01-01 to 2026-11-29
        days * DAY + 13 * 3600
    }

    fn local(h: i64, m: i64, day_offset: i64) -> i64 {
        day_start(now(), OFFSET) + day_offset * DAY + h * 3600 + m * 60
    }

    #[test]
    fn non_ascii_clock_digits_are_rejected_not_a_panic() {
        for word in ["１pm", "１２pm", "6３0pm", "٦pm", "ß30pm"] {
            assert_eq!(parse_clock(word), None, "{word}");
        }
        assert_eq!(parse_clock("630pm"), Some((6, 30, Meridiem::Pm)));
    }

    #[test]
    fn long_date_names_the_local_day() {
        // 2026-12-01 23:30 UTC is still Tuesday in UTC, but Wednesday at UTC+1.
        let at = 1_796_167_800;
        assert_eq!(long_date(at, 0), "Tuesday, 1 December");
        assert_eq!(long_date(at, 3600), "Wednesday, 2 December");
    }

    #[test]
    fn civil_matches_known_dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20_786), (2026, 11, 29));
    }

    #[test]
    fn reminder_phrases() {
        let cases = [
            ("remind me at 6 to call Sam", "call Sam", local(18, 0, 0)),
            ("Remind me to call Sam at 6pm", "call Sam", local(18, 0, 0)),
            ("remind me at 9am to stretch", "stretch", local(9, 0, 1)),
            (
                "remind me at 15:30 to stand up",
                "stand up",
                local(15, 30, 0),
            ),
            ("remind me at 1 to eat", "eat", local(1, 0, 1)),
            (
                "remind me tomorrow at 9 to email Jo",
                "email Jo",
                local(9, 0, 1),
            ),
            (
                "remind me in 20 minutes to check the oven",
                "check the oven",
                now() + 1200,
            ),
            (
                "remind me in 2h that the build is done",
                "the build is done",
                now() + 7200,
            ),
            ("remind me in half an hour about tea.", "tea", now() + 1800),
            (
                "remind me tonight to water plants",
                "water plants",
                local(20, 0, 0),
            ),
        ];
        for (input, text, due) in cases {
            assert_eq!(
                parse_command(input, now(), OFFSET),
                Some(Command::Remind {
                    text: text.into(),
                    due
                }),
                "{input}"
            );
        }
    }

    #[test]
    fn non_commands_stay_chat() {
        for input in [
            "remind me what a monad is",
            "today is nice",
            "notes on rust lifetimes?",
            "focus on what matters",
            "remind me at 25 to x",
            "remind me in 20 minutes",
            "what is a todo list",
            "task manager is slow, why?",
            "note that rust 2024 changed this, right?",
            "remind me at 6 to call Sam?",
        ] {
            assert_eq!(parse_command(input, now(), OFFSET), None, "{input}");
        }
    }

    #[test]
    fn spoken_and_spaced_meridiems() {
        let remind = |input: &str| parse_command(input, now(), OFFSET);
        assert_eq!(
            remind("remind me at 6:30 p.m. to call Sam."),
            Some(Command::Remind {
                text: "call Sam".into(),
                due: local(18, 30, 0)
            })
        );
        assert_eq!(
            remind("remind me at 6 pm to x"),
            Some(Command::Remind {
                text: "x".into(),
                due: local(18, 0, 0)
            })
        );
        assert_eq!(
            remind("Remind me at 7.15am to x"),
            Some(Command::Remind {
                text: "x".into(),
                due: local(7, 15, 1)
            })
        );
        assert_eq!(parse_due("6 pm", now(), OFFSET), Some(local(18, 0, 0)));
        assert_eq!(
            remind("remind me at 630 pm to call Sam."),
            Some(Command::Remind {
                text: "call Sam".into(),
                due: local(18, 30, 0)
            })
        );
        assert_eq!(
            parse_due("1830", now(), OFFSET),
            None,
            "no am/pm: not a time"
        );
        // "pm" alone after a non-clock word is left as text.
        assert_eq!(
            remind("remind me at 6 to email PM team"),
            Some(Command::Remind {
                text: "email PM team".into(),
                due: local(18, 0, 0)
            })
        );
    }

    #[test]
    fn case_changing_characters_dont_panic() {
        // 'İ' lowercases to 3 bytes from 2, the Kelvin sign 'K' to 1 byte from 3.
        for input in [
            "remind me İİİİİİİİİİİ at 6 to x",
            "remind me KKKKKKKKKK at 6 to x",
            "Remind me at 6 to call İpek",
            "todo İİİ",
            "tasK list",
            "KKKKKKKKKKKKKKKKKKKK remind me",
            "remindme at 6 to x",
        ] {
            let _ = parse_command(input, now(), OFFSET);
        }
        assert_eq!(
            parse_command("Remind me at 6 to call İpek", now(), OFFSET),
            Some(Command::Remind {
                text: "call İpek".into(),
                due: local(18, 0, 0)
            })
        );
        assert_eq!(parse_command("remindme at 6 to x", now(), OFFSET), None);
    }

    #[test]
    fn todo_note_focus() {
        assert_eq!(
            parse_command("todo: Buy milk", now(), OFFSET),
            Some(Command::Todo("Buy milk".into()))
        );
        assert_eq!(
            parse_command("Note the wifi code is 1234", now(), OFFSET),
            Some(Command::Note("the wifi code is 1234".into()))
        );
        assert_eq!(
            parse_command("focus", now(), OFFSET),
            Some(Command::Focus(Duration::from_secs(1500)))
        );
        assert_eq!(
            parse_command("focus for 50 minutes", now(), OFFSET),
            Some(Command::Focus(Duration::from_secs(3000)))
        );
    }

    #[test]
    fn formats_times() {
        assert_eq!(clock(local(18, 5, 0), OFFSET), "6:05 PM");
        assert_eq!(clock(local(0, 0, 0), OFFSET), "12:00 AM");
        assert_eq!(when(local(9, 0, 1), now(), OFFSET), "Tomorrow 9:00 AM");
        // 2026-12-03 is a Thursday.
        assert_eq!(when(local(9, 0, 4), now(), OFFSET), "Thu 3 Dec 9:00 AM");
    }

    #[test]
    fn due_field() {
        assert_eq!(parse_due("6pm", now(), OFFSET), Some(local(18, 0, 0)));
        assert_eq!(parse_due("20m", now(), OFFSET), Some(now() + 1200));
        assert_eq!(
            parse_due("tomorrow 9am", now(), OFFSET),
            Some(local(9, 0, 1))
        );
        assert_eq!(parse_due("whenever", now(), OFFSET), None);
    }

    #[test]
    fn streaks() {
        assert_eq!(streak(&[], 10), 0);
        assert_eq!(streak(&[10, 9, 8, 6], 10), 3);
        assert_eq!(
            streak(&[9, 8], 10),
            2,
            "today not done yet keeps the streak"
        );
        assert_eq!(streak(&[8, 7], 10), 0);
    }

    fn temp_db(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("bloop-companion-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("bloop.sqlite3")
    }

    #[test]
    fn storage_round_trip_and_reminders() {
        let db = temp_db("store");
        let n = now();
        let add = |text: &str, due| Change::AddTask {
            text: text.into(),
            due,
        };
        apply(&db, add("later", Some(n + 600)), n, OFFSET).unwrap();
        apply(&db, add("soon", Some(n + 60)), n, OFFSET).unwrap();
        let data = apply(&db, add("anytime", None), n, OFFSET).unwrap();
        assert_eq!(data.next_reminder().unwrap().text, "soon");
        assert!(data.due_reminders(n).is_empty());
        let due: Vec<i64> = data.due_reminders(n + 61).iter().map(|t| t.id).collect();
        assert_eq!(due.len(), 1);
        let data = apply(&db, Change::MarkFired(due.clone()), n, OFFSET).unwrap();
        assert_eq!(data.next_reminder().unwrap().text, "later");
        let data = apply(&db, Change::Snooze(due[0], 300), n, OFFSET).unwrap();
        assert_eq!(data.next_reminder().unwrap().text, "soon");

        let plan = data.plan(n, OFFSET);
        assert_eq!(plan.timed.len(), 2);
        assert_eq!(plan.anytime[0].text, "anytime");

        assert!(apply(&db, add("  ", None), n, OFFSET).is_err());
        let data = apply(&db, Change::AddNote("wifi 1234".into()), n, OFFSET).unwrap();
        let note = data.notes[0].id;
        let data = apply(&db, Change::EditNote(note, "wifi 5678".into()), n, OFFSET).unwrap();
        assert_eq!(data.notes[0].text, "wifi 5678");

        let data = apply(&db, Change::AddHabit("Read".into()), n, OFFSET).unwrap();
        let habit = data.habits[0].id;
        let data = apply(&db, Change::ToggleHabit(habit), n, OFFSET).unwrap();
        assert!(data.habits[0].done_today);
        assert_eq!(data.habits[0].streak, 1);
        let data = apply(&db, Change::ToggleHabit(habit), n, OFFSET).unwrap();
        assert!(!data.habits[0].done_today);
        let data = apply(&db, Change::DeleteHabit(habit), n, OFFSET).unwrap();
        assert!(data.habits.is_empty());
        std::fs::remove_dir_all(db.parent().unwrap()).unwrap();
    }
}
