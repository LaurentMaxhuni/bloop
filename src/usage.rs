//! Usage of the user's coding tools, read from files those tools already keep on disk.
//!
//! - Codex writes `token_count` events with its plan's rate limits (percent used of the
//!   5-hour and weekly windows) into `$CODEX_HOME/sessions/**/rollout-*.jsonl`.
//! - Claude Code writes each reply's token usage into `$CLAUDE_CONFIG_DIR/projects/**/*.jsonl`.
//!   It keeps no limit percentage on disk, so only token totals are shown for it.
//!
//! Nothing here touches the network. Only numeric fields are kept; transcript text is
//! never stored or returned. Reading is blocking and runs on user action (opening the
//! Usage page or pressing Refresh), never on a timer.

use serde::Deserialize;
use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How far back from the end of a Codex session file to look for the latest limits.
const CODEX_TAIL: u64 = 1024 * 1024;
/// Newest Codex session files tried before giving up.
const CODEX_FILES: usize = 20;
/// Claude Code totals cover at most this long.
const WEEK: Duration = Duration::from_secs(7 * 24 * 3600);
const FIVE_HOURS: Duration = Duration::from_secs(5 * 3600);

/// One rate-limit window of a Codex plan.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub used_percent: f64,
    pub window_minutes: u64,
    /// Unix seconds.
    pub resets_at: Option<i64>,
}

impl Window {
    /// Percent used now: a window whose reset time has passed counts as empty.
    pub fn percent_at(&self, now: SystemTime) -> f64 {
        match self.resets_at {
            Some(reset) if reset <= unix(now) => 0.0,
            _ => self.used_percent.clamp(0.0, 100.0),
        }
    }

    /// Seconds until the window resets, if it hasn't already.
    pub fn resets_in(&self, now: SystemTime) -> Option<u64> {
        let left = self.resets_at? - unix(now);
        (left > 0).then_some(left as u64)
    }

    /// "5-hour", "Weekly" or "N-minute".
    pub fn label(&self) -> String {
        match self.window_minutes {
            300 => "5-hour limit".into(),
            10080 => "Weekly limit".into(),
            m if m % 1440 == 0 => format!("{}-day limit", m / 1440),
            m if m % 60 == 0 => format!("{}-hour limit", m / 60),
            m => format!("{m}-minute limit"),
        }
    }
}

/// The latest Codex plan limits found on disk.
#[derive(Debug, Clone, PartialEq)]
pub struct CodexLimits {
    pub plan: Option<String>,
    pub primary: Option<Window>,
    pub secondary: Option<Window>,
    /// When Codex last wrote them (the session file's modified time).
    pub seen_at: Option<SystemTime>,
}

/// Claude Code token totals over a span.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    pub replies: u64,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Totals {
    /// Every token sent or received, cache reads included.
    pub fn all(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }

    fn add(&mut self, usage: &RawUsage) {
        self.replies += 1;
        self.input += usage.input_tokens;
        self.output += usage.output_tokens;
        self.cache_read += usage.cache_read_input_tokens;
        self.cache_write += usage.cache_creation_input_tokens;
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClaudeUsage {
    pub last_5h: Totals,
    pub last_7d: Totals,
}

/// What the Usage page shows. `Ok(None)` means the tool isn't installed or has no data yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub codex: Result<Option<CodexLimits>, String>,
    pub claude: Result<Option<ClaudeUsage>, String>,
    pub taken_at: SystemTime,
}

/// Reads both tools' files from their default (or environment-overridden) folders.
pub fn read() -> Snapshot {
    let now = SystemTime::now();
    Snapshot {
        codex: codex_dir().map_or(Ok(None), |dir| codex_limits(&dir)),
        claude: claude_dir().map_or(Ok(None), |dir| claude_usage(&dir, now)),
        taken_at: now,
    }
}

fn home() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn codex_dir() -> Option<PathBuf> {
    env_dir("CODEX_HOME")
        .or_else(|| home().map(|h| h.join(".codex")))
        .map(|d| d.join("sessions"))
}

fn claude_dir() -> Option<PathBuf> {
    env_dir("CLAUDE_CONFIG_DIR")
        .or_else(|| home().map(|h| h.join(".claude")))
        .map(|d| d.join("projects"))
}

/// Every `*.jsonl` under `dir` with its modified time. Missing folders yield nothing.
fn jsonl_files(dir: &Path, out: &mut Vec<(SystemTime, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            jsonl_files(&path, out);
        } else if kind.is_file() && path.extension().is_some_and(|e| e == "jsonl") {
            let modified = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(UNIX_EPOCH);
            out.push((modified, path));
        }
    }
}

/// The newest limits in the newest Codex session that has any.
pub fn codex_limits(sessions: &Path) -> Result<Option<CodexLimits>, String> {
    if !sessions.is_dir() {
        return Ok(None);
    }
    let mut files = Vec::new();
    jsonl_files(sessions, &mut files);
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    for (modified, path) in files.into_iter().take(CODEX_FILES) {
        // A file Codex is rewriting (or that's locked) is skipped, not fatal.
        let Ok(tail) = read_tail(&path, CODEX_TAIL) else {
            continue;
        };
        if let Some(mut limits) = latest_codex_limits(&tail) {
            limits.seen_at = Some(modified);
            return Ok(Some(limits));
        }
    }
    Ok(None)
}

fn read_tail(path: &Path, max: u64) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(max)))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[derive(Deserialize)]
struct CodexLine {
    payload: Option<CodexPayload>,
}

#[derive(Deserialize)]
struct CodexPayload {
    #[serde(rename = "type")]
    kind: Option<String>,
    rate_limits: Option<RawLimits>,
}

#[derive(Deserialize)]
struct RawLimits {
    primary: Option<RawWindow>,
    secondary: Option<RawWindow>,
    plan_type: Option<String>,
    /// `codex` is the plan's main limit; other ids (seen: `premium`) are separate meters.
    limit_id: Option<String>,
}

#[derive(Deserialize)]
struct RawWindow {
    used_percent: f64,
    window_minutes: Option<u64>,
    resets_at: Option<i64>,
}

impl From<RawWindow> for Window {
    fn from(raw: RawWindow) -> Self {
        Window {
            used_percent: raw.used_percent,
            window_minutes: raw.window_minutes.unwrap_or(0),
            resets_at: raw.resets_at,
        }
    }
}

/// The last `token_count` event in `text` that carries limits. A partial first line
/// (from reading a tail) fails to parse and is skipped.
fn latest_codex_limits(text: &str) -> Option<CodexLimits> {
    text.lines().rev().find_map(|line| {
        if !line.contains("\"rate_limits\"") {
            return None;
        }
        let payload = serde_json::from_str::<CodexLine>(line).ok()?.payload?;
        if payload.kind.as_deref() != Some("token_count") {
            return None;
        }
        let raw = payload.rate_limits?;
        if raw.limit_id.as_deref().is_some_and(|id| id != "codex") {
            return None;
        }
        if raw.primary.is_none() && raw.secondary.is_none() {
            return None;
        }
        Some(CodexLimits {
            plan: raw.plan_type,
            primary: raw.primary.map(Window::from),
            secondary: raw.secondary.map(Window::from),
            seen_at: None,
        })
    })
}

#[derive(Deserialize)]
struct ClaudeLine {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    message: Option<ClaudeMessage>,
}

#[derive(Deserialize)]
struct ClaudeMessage {
    id: Option<String>,
    usage: Option<RawUsage>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawUsage {
    input_tokens: u64,
    output_tokens: u64,
    cache_creation_input_tokens: u64,
    cache_read_input_tokens: u64,
}

/// Token totals from Claude Code transcripts changed in the last week.
pub fn claude_usage(projects: &Path, now: SystemTime) -> Result<Option<ClaudeUsage>, String> {
    if !projects.is_dir() {
        return Ok(None);
    }
    let week_ago = now.checked_sub(WEEK).unwrap_or(UNIX_EPOCH);
    let mut files = Vec::new();
    jsonl_files(projects, &mut files);
    let mut usage = ClaudeUsage::default();
    // One reply can be logged on several lines (and again in a resumed session).
    let mut seen = HashSet::new();
    for (_, path) in files.into_iter().filter(|(m, _)| *m >= week_ago) {
        let Ok(file) = File::open(&path) else {
            continue;
        };
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            add_claude_line(&line, now, &mut seen, &mut usage);
        }
    }
    Ok(Some(usage))
}

fn add_claude_line(
    line: &str,
    now: SystemTime,
    seen: &mut HashSet<(String, String)>,
    usage: &mut ClaudeUsage,
) {
    if !line.contains("\"usage\"") || !line.contains("\"assistant\"") {
        return;
    }
    let Ok(entry) = serde_json::from_str::<ClaudeLine>(line) else {
        return;
    };
    if entry.kind.as_deref() != Some("assistant") {
        return;
    }
    let Some(at) = entry.timestamp.as_deref().and_then(parse_rfc3339) else {
        return;
    };
    let Some(message) = entry.message else {
        return;
    };
    let Some(tokens) = message.usage else {
        return;
    };
    if let (Some(id), Some(request)) = (message.id, entry.request_id)
        && !seen.insert((id, request))
    {
        return;
    }
    let age = now.duration_since(at).unwrap_or_default();
    if age <= WEEK {
        usage.last_7d.add(&tokens);
        if age <= FIVE_HOURS {
            usage.last_5h.add(&tokens);
        }
    }
}

/// `2026-11-14T19:53:05.292Z` (UTC, optional fraction) to a time.
fn parse_rfc3339(s: &str) -> Option<SystemTime> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || !s.ends_with('Z') {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, sec) = (num(11..13)?, num(14..16)?, num(17..19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    // Days from civil (Howard Hinnant's algorithm).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = days * 86_400 + h * 3600 + mi * 60 + sec;
    u64::try_from(secs)
        .ok()
        .map(|s| UNIX_EPOCH + Duration::from_secs(s))
}

fn unix(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// `1.2M`, `34k`, `512`.
pub fn compact(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}k", n as f64 / 1e3).replace(".0k", "k"),
        1_000_000..1_000_000_000 => format!("{:.1}M", n as f64 / 1e6).replace(".0M", "M"),
        _ => format!("{:.1}B", n as f64 / 1e9).replace(".0B", "B"),
    }
}

/// `2h 10m`, `3d 4h`, `45m`, `under a minute`.
pub fn span(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs % 86_400 / 3600, secs % 3600 / 60);
    match (d, h, m) {
        (0, 0, 0) => "under a minute".into(),
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN_COUNT: &str = r#"{"timestamp":"2026-11-29T19:10:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{}},"rate_limits":{"limit_id":"codex","primary":{"used_percent":52.0,"window_minutes":300,"resets_at":1795986386},"secondary":{"used_percent":8.0,"window_minutes":10080,"resets_at":1796573186},"credits":{"has_credits":false},"plan_type":"plus"}}}"#;

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn codex_takes_the_last_token_count() {
        let older = TOKEN_COUNT.replace("52.0", "10.0");
        let text = format!(
            "{older}\n{TOKEN_COUNT}\n{{\"type\":\"response_item\",\"payload\":{{\"type\":\"message\"}}}}\n"
        );
        let limits = latest_codex_limits(&text).unwrap();
        assert_eq!(limits.plan.as_deref(), Some("plus"));
        let primary = limits.primary.unwrap();
        assert_eq!(primary.used_percent, 52.0);
        assert_eq!(primary.label(), "5-hour limit");
        assert_eq!(limits.secondary.unwrap().label(), "Weekly limit");
    }

    #[test]
    fn codex_skips_null_limits_and_a_cut_first_line() {
        let null = r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":null}}"#;
        let cut = &TOKEN_COUNT[40..];
        assert!(latest_codex_limits(&format!("{cut}\n{null}")).is_none());
        let found = latest_codex_limits(&format!("{TOKEN_COUNT}\n{null}")).unwrap();
        assert!(found.primary.is_some());
        // A later event for another meter doesn't replace the main limit.
        let premium = TOKEN_COUNT
            .replace("\"codex\"", "\"premium\"")
            .replace("52.0", "1.0");
        let main = latest_codex_limits(&format!("{TOKEN_COUNT}\n{premium}")).unwrap();
        assert_eq!(main.primary.unwrap().used_percent, 52.0);
    }

    #[test]
    fn a_passed_reset_reads_as_empty() {
        let w = Window {
            used_percent: 80.0,
            window_minutes: 300,
            resets_at: Some(1000),
        };
        assert_eq!(w.percent_at(at(999)), 80.0);
        assert_eq!(w.resets_in(at(940)), Some(60));
        assert_eq!(w.percent_at(at(1000)), 0.0);
        assert_eq!(w.resets_in(at(1000)), None);
    }

    #[test]
    fn codex_reads_the_newest_session_with_limits() {
        let dir = std::env::temp_dir().join(format!("bloop-usage-codex-{}", std::process::id()));
        let day = dir.join("2026").join("11").join("29");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(day.join("rollout-a.jsonl"), format!("{TOKEN_COUNT}\n")).unwrap();
        // A newer session that hasn't reported limits yet falls back to the older one.
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(day.join("rollout-b.jsonl"), "{\"type\":\"session_meta\"}\n").unwrap();
        let limits = codex_limits(&dir).unwrap().unwrap();
        assert_eq!(limits.primary.unwrap().used_percent, 52.0);
        assert!(limits.seen_at.is_some());
        assert_eq!(codex_limits(&dir.join("missing")), Ok(None));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn assistant(ts: &str, id: &str, req: &str, out: u64) -> String {
        format!(
            r#"{{"type":"assistant","timestamp":"{ts}","requestId":"{req}","message":{{"id":"{id}","model":"m","content":[{{"type":"text","text":"secret"}}],"usage":{{"input_tokens":2,"cache_creation_input_tokens":100,"cache_read_input_tokens":50,"output_tokens":{out},"service_tier":"standard"}}}}}}"#
        )
    }

    #[test]
    fn claude_totals_by_window_and_dedupes_replies() {
        let now = parse_rfc3339("2026-11-29T20:00:00Z").unwrap();
        let mut usage = ClaudeUsage::default();
        let mut seen = HashSet::new();
        for line in [
            assistant("2026-11-29T19:00:00Z", "a", "r1", 10),
            assistant("2026-11-29T19:00:00Z", "a", "r1", 10), // same reply logged twice
            assistant("2026-11-27T12:00:00Z", "b", "r2", 5),
            assistant("2026-11-01T12:00:00Z", "c", "r3", 7), // older than a week
            r#"{"type":"user","message":{"content":"usage"}}"#.into(),
            "not json".into(),
        ] {
            add_claude_line(&line, now, &mut seen, &mut usage);
        }
        assert_eq!(usage.last_5h.replies, 1);
        assert_eq!(usage.last_5h.output, 10);
        assert_eq!(usage.last_5h.all(), 162);
        assert_eq!(usage.last_7d.replies, 2);
        assert_eq!(usage.last_7d.output, 15);
    }

    #[test]
    fn rfc3339_parses_utc_and_rejects_junk() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(UNIX_EPOCH));
        assert_eq!(
            parse_rfc3339("2026-11-14T19:53:05.292Z"),
            Some(at(1_794_685_985))
        );
        assert_eq!(
            parse_rfc3339("2024-02-29T00:00:00Z"),
            Some(at(1_709_164_800))
        );
        for bad in [
            "",
            "2026-13-01T00:00:00Z",
            "2026-11-14 19:53:05Z",
            "2026-11-14T19:53:05+01:00",
        ] {
            assert_eq!(parse_rfc3339(bad), None, "{bad}");
        }
    }

    #[test]
    fn formats() {
        assert_eq!(compact(512), "512");
        assert_eq!(compact(34_000), "34k");
        assert_eq!(compact(1_250_000), "1.2M");
        assert_eq!(span(30), "under a minute");
        assert_eq!(span(45 * 60), "45m");
        assert_eq!(span(2 * 3600 + 600), "2h 10m");
        assert_eq!(span(3 * 86_400 + 4 * 3600), "3d 4h");
    }
}
