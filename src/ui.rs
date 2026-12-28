mod app_window;
mod appear;
use appear::appear;
mod chat_motion;
mod chats;
mod companion;
mod dashboard;
mod dictation;
mod ellipsis;
mod focus;
mod glow;
mod jobs;
mod live;
mod media;
mod onboarding;
mod page;
mod rich;
mod slides;
mod switch;
mod talk;
mod tip;
mod wake;

pub use chats::ChatAction;
pub use dashboard::{AppPage, ProfileEdit, RecordInput, Recording, ShortcutSlot};

use crate::{
    icons::{self, Icon},
    mascot::{self, Mascot, Mood, Notch},
    platform,
    presence::{Event, Presence, Shape, State},
    style::{self, MEDIUM, Tokens, Variant},
};
use bloop::{
    chatgpt::{self, AccountStatus},
    config::{
        Accent, Config, ContextMode, Destination, HOVER_DELAYS_MS, Look, NotchPosition, NotchWidth,
        Provider, ReduceMotion, ThemeChoice,
    },
    diagnose,
    launch::{Launch, Startup, startup},
    model::{self, Chat, MAX_PROMPT, MAX_TURNS, Turn},
    motion::{self, Feel, SizeSpring, Spring},
    onboarding::{self as setup, Choice, Detection, Onboarding},
    provider::{self, ChatGptModel, StreamEvent},
    secrets::{self, KeySource},
    storage,
    update::{self, Release, Version},
    usage,
};
use iced::{
    Alignment, Element, Length, Padding, Size, Subscription, Task, Theme,
    futures::SinkExt,
    widget::{
        self, Space, button, canvas, column, container, pick_list, row, scrollable, stack, text,
        text_editor, text_input,
    },
    window,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

/// Starting window size; `place_window` resizes it to `canvas_size` once it exists.
pub const SLIVER: Size = Size::new(120.0, 5.0);
/// Width of the concave curves where the notch meets the top of the screen.
const SHOULDER: f32 = 16.0;
const COMPACT_SHOULDER: f32 = 10.0;
/// Time between scheduled update checks.
const UPDATE_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// First wait after a scheduled check or download fails; it doubles up to [`UPDATE_EVERY`].
/// Sign-in starts bloop before the network is often up, so the first check can fail.
const UPDATE_RETRY: Duration = Duration::from_secs(5 * 60);
/// Collapsed and untouched for this long, the mascot dozes off.
/// The part of reply `index` on screen: all of it, except while the newest one types out
/// (`reveal` bytes of it).
fn shown(turns: &[Turn], reveal: Option<usize>, index: usize) -> &str {
    let Some(turn) = turns.get(index) else {
        return "";
    };
    match reveal {
        Some(end) if index + 1 == turns.len() => {
            turn.assistant.get(..end).unwrap_or(&turn.assistant)
        }
        _ => &turn.assistant,
    }
}

const NAP_AFTER: Duration = Duration::from_secs(45);

/// The notch window: borderless, transparent, always on top and out of the taskbar.
pub fn notch_settings() -> window::Settings {
    let mut settings = window::Settings {
        size: SLIVER,
        position: window::Position::SpecificWith(|size: Size, monitor: Size| {
            platform::primary_position(size)
                .unwrap_or(iced::Point::new((monitor.width - size.width) / 2.0, 0.0))
        }),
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
    #[cfg(target_os = "linux")]
    {
        // Hidden until `platform::prepare_notch` has set its window type (see `open_notch`).
        settings.visible = false;
        settings.platform_specific.application_id = "bloop".into();
        settings.icon = platform::linux::icon::window_icon();
    }
    settings
}

/// The notch's window title on Linux, which tiling-desktop window rules match.
#[cfg(target_os = "linux")]
pub const NOTCH_TITLE: &str = "bloop notch";

#[derive(Debug, Clone)]
pub enum Message {
    Window(Option<window::Id>),
    /// Linux: the hidden notch has its window type and can be shown.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    NotchPrepared(window::Id),
    /// Boxed: `Loaded` (settings included) is much larger than the other messages.
    Loaded(Box<Result<storage::Loaded, String>>),
    /// A queued storage job finished (see `jobs`).
    JobDone(jobs::Done),
    Platform(platform::Event),
    /// Shortcut-like toggle: opens from anywhere, closes when open.
    Toggle,
    /// Click on the compact pill.
    OpenClick,
    /// Cursor entered (true) or left (false) a window.
    Cursor(window::Id, bool),
    /// A window gained (true) or lost (false) focus.
    Focus(window::Id, bool),
    /// Show the app window, opening it if needed.
    OpenWindow,
    /// The user asked to close a window (title-bar X, Alt+F4).
    CloseRequested(window::Id),
    /// A window finished closing.
    WindowClosed(window::Id),
    /// A presence deadline (hover/leave/peek) may have passed.
    Deadline(Instant),
    FullscreenPoll,
    PeekTest,
    /// To-dos, reminders, notes, habits and focus.
    Companion(companion::Action),
    /// Dictation shortcuts, recording, transcription and the Dictation page.
    Dictation(dictation::Action),
    /// Open the app window on the Dictation page.
    ShowDictationSetup,
    /// Media keys and volume from the notch.
    Media(platform::MediaControl),
    /// Seek drags and the Music slide's position tick.
    Music(media::Action),
    /// The dictation bubble's window exists; make it a no-activate overlay.
    BubbleOpened(window::Id),
    /// The slides panel: switching slides, opening the chat, the clock and the weather.
    Slides(slides::Action),
    /// "Hey bloop" on or off, and what the listener heard.
    Wake(wake::Action),
    /// Bloop's voice overlay under the notch.
    Talk(talk::Action),
    /// Re-read the coding tools' usage files (Usage page).
    RefreshUsage,
    UsageLoaded(Box<usage::Snapshot>),
    Frame(Instant),
    /// The conversation's scroll position or content size changed.
    Scrolled(scrollable::Viewport),
    /// Logical height of the work area the notch was just placed on, when the platform knows it.
    /// Tagged with the placement that asked, so a late answer to an older one is dropped.
    WorkArea(u32, Option<f32>),
    /// Mascot animation frame while it is moving.
    Tick(Instant),
    /// Low-frequency wake-up at rest so the mascot can blink.
    Blink(Instant),
    Input(String),
    Send,
    Suggest(&'static str),
    Chunk(u64, StreamEvent),
    Finished(u64, Result<(), String>),
    Cancel,
    /// Send the last prompt again, replacing its reply.
    Retry,
    /// Put the last prompt back in the input; sending replaces that turn.
    EditLast,
    CancelEdit,
    /// Copy a reply's code block (or a whole reply) to the clipboard.
    CopyCode(String),
    /// A copy's check has shown long enough, unless a newer copy came since.
    CopyExpired(u64),
    /// A link in a reply was clicked.
    OpenLink(String),
    Provider(Provider),
    Endpoint(String),
    Model(String),
    Instructions(text_editor::Action),
    ChatGptLoaded(Result<AccountStatus, String>),
    ChatGptSignIn(bool),
    ChatGptCancel,
    ChatGptSignedIn(Result<AccountStatus, String>),
    ChatGptSignOut,
    ChatGptSignedOut(Result<(AccountStatus, bool), String>),
    ChatGptRefreshModels,
    ChatGptModels(Result<Vec<ChatGptModel>, String>),
    Shortcut(String),
    /// Start recording a shortcut from key presses, or stop and save it.
    RecordShortcut(ShortcutSlot),
    /// A key event in a window while a shortcut is recording.
    RecordKey(window::Id, RecordInput),
    SaveSettings,
    Theme,
    /// Start a fresh chat; the current one stays in the chat list.
    NewChat,
    /// Switch the chat's model profile (a chat with history starts a new chat instead).
    PickProfile(u32),
    /// Attach the clipboard's text to the next prompt, opening the notch.
    AskClipboard,
    /// Clipboard text read for the chat with this id.
    Clipboard(i64, Option<String>),
    /// Tie a key saved by an older bloop to the Model page's endpoint.
    BindLegacyKey,
    RemoveAttachment,
    /// Show the chat list in the app window.
    ShowChats,
    Chat(ChatAction),
    EditProfile(u32),
    NewProfile,
    /// Ask before deleting a saved profile.
    DeleteProfile(u32),
    DeleteProfileConfirm,
    DeleteProfileCancel,
    /// Make a profile the one new chats start on; applies and saves at once.
    SetDefaultProfile(u32),
    ProfileName(String),
    AskShortcut(String),
    /// Check the Model page's provider, endpoint and model without sending a chat.
    TestConnection,
    Tested(u64, diagnose::Report),
    Quit,
    QuitWithoutSaving,
    Escape(window::Id),
    /// Up (true) or Down in the notch: step through this chat's earlier prompts.
    Recall(window::Id, bool),
    /// Left or right arrow while nothing has focus: the previous or next slide.
    SlideKey(window::Id, i32),
    /// Ctrl+N in the notch.
    NewChatKey(window::Id),
    OnboardNext,
    OnboardBack,
    OnboardSkip,
    Detect,
    Detected(Vec<Choice>),
    PickChoice(Choice),
    ApiKey(String),
    PasteKey,
    KeyPasted(Provider, String, ProfileEdit, Option<String>),
    RemoveKey,
    SetLight(bool),
    SetAutostart(bool),
    /// Linux tiling desktops: copy the window rule that floats the notch.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    CopyTilingRule(String),
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    DismissTilingRule,
    ShowSetup,
    /// The icon font finished loading (true) or failed (false: keep word labels).
    FontLoaded(bool),
    /// Show a dashboard page in the app window.
    ShowPage(AppPage),
    SetTheme(ThemeChoice),
    SetContext(ContextMode),
    SetAccent(Accent),
    SetFeel(Feel),
    SetReduceMotion(ReduceMotion),
    SetNotchWidth(NotchWidth),
    SetNotchPosition(NotchPosition),
    SetMascot(bool),
    /// Dress the mascot (Appearance page); applies and saves at once.
    SetLook(Look),
    /// A random hat, glasses, outfit and colour.
    ShuffleLook,
    /// A click on Bloop: a little giggle.
    PokeMascot,
    SetHoverDelay(u16),
    /// Coarse clock for the update schedule.
    UpdateTick(Instant),
    CheckUpdates {
        manual: bool,
    },
    /// Result of a check; `true` when the user asked for it.
    UpdateChecked(bool, Result<Option<Release>, String>),
    UpdateCacheChecked(Option<(Version, PathBuf)>),
    UpdateProgress(Version, u8),
    UpdateReady(Result<(Version, PathBuf), String>),
    InstallUpdate,
    /// Opens the release page of an update this copy can't install itself.
    OpenReleasePage,
    SetAutoUpdate(bool),
}

/// Where self-update stands.
#[derive(Debug, Clone, PartialEq)]
pub enum UpdateState {
    Idle,
    Checking,
    Downloading(Version, u8),
    Ready(Version, PathBuf),
    Failed(String),
}

pub struct Island {
    config: Config,
    draft_config: Config,
    instructions_editor: text_editor::Content,
    turns: Vec<Turn>,
    /// Parsed assistant replies, one per turn (see `sync_replies`).
    replies: Vec<rich::Reply>,
    /// Bytes of the newest reply shown so far while it types out; `None` shows it all.
    /// Streamed text arrives in bursts, so the view reveals it at a steady pace.
    reveal: Option<usize>,
    /// The reaction Bloop has once the newest reply has finished typing out.
    after_reveal: Option<Mood>,
    /// The code block or reply last copied, so its button shows a check for a moment.
    copied: Option<String>,
    /// Counts copies, so only the newest one's timer clears the check.
    copy_generation: u64,
    /// The chat's micro-animations (send button, bubbles, reply, shake, copy).
    fx: chat_motion::ChatMotion,
    input: String,
    /// The input holds the last prompt for Edit & resend.
    editing: bool,
    /// The input holds the prompt of this turn, recalled with Up; typing clears it.
    recall: Option<usize>,
    status: String,
    desktop_warning: String,
    /// A shortcut being recorded on the Shortcut & startup page.
    recording: Option<Recording>,
    /// Linux Wayland: shortcuts as the desktop reports them, `(id, key combination)`.
    system_shortcuts: Vec<(String, String)>,
    /// Lasting notes about this desktop (no tray, no XWayland).
    desktop_notes: Vec<String>,
    storage_warning: String,
    loading: bool,
    presence: Presence,
    /// The dashboard page showing in the app window.
    page: AppPage,
    /// The chat in the notch; its turns are `turns`.
    chat: Chat,
    /// Saved chats, newest first (the current one once it has turns).
    chats: Vec<Chat>,
    /// Clipboard text for the next prompt, and whether it was cut to fit.
    attachment: Option<(String, bool)>,
    chat_query: String,
    /// Search results; `None` lists every chat.
    chat_hits: Option<Vec<(Chat, String)>>,
    search_id: u64,
    search_running: Option<u64>,
    search_ready: bool,
    renaming: Option<(i64, String)>,
    confirm_delete: Option<i64>,
    deleting: std::collections::HashSet<i64>,
    /// Storage jobs waiting their turn; `saving` is true while one runs.
    jobs: std::collections::VecDeque<jobs::Job>,
    /// Latest turns that SQLite failed to save, including chats no longer in the notch.
    failed_saves: std::collections::HashMap<i64, (Chat, Vec<Turn>)>,
    /// Restart to update once the queue is empty.
    install_after_save: bool,
    /// The chat the Chats page asked to open, until the queue has read it. Anything that
    /// changes the notch's chat meanwhile clears it, so a late read can't replace it.
    opening: Option<i64>,
    /// An older bloop's key, not tied to any server, is still saved.
    legacy_key: bool,
    chats_notice: String,
    /// Which model profile the Model page edits.
    profile_edit: ProfileEdit,
    profile_name: String,
    /// The saved profile waiting for a yes before it's deleted.
    confirm_profile_delete: Option<u32>,
    /// The last Test connection result for the fields as they are; cleared when they change.
    connection: Option<diagnose::Report>,
    /// A Test connection is running; its id, so a stale answer is ignored.
    testing: Option<u64>,
    test_id: u64,
    /// Drawn notch size; the OS window stays at `canvas_size` and never animates.
    spring: SizeSpring,
    /// The spring is heading somewhere bigger, so it may overshoot a little.
    growing: bool,
    /// Previous frame time while the spring moves.
    last_frame: Option<Instant>,
    /// Size and offset the click-through region was last cut for, in whole pixels.
    region: Option<(i32, i32, i32)>,
    /// How many times the region was cut; lets tests see the final cut.
    region_cuts: u32,
    /// Logical height of the screen's work area under the notch, once placed.
    work_height: Option<f32>,
    /// Whether the conversation keeps to the newest text as a reply streams.
    follow: Follow,
    /// Frame intervals while animating, written to `BLOOP_FRAME_LOG` when it settles.
    frame_log: Vec<f32>,
    /// Windows' "Animation effects" setting is off.
    system_reduce: bool,
    /// Header buttons show icons once the icon font has loaded.
    icons_ready: bool,
    /// The icon font was requested; Iced can only load fonts once a window exists.
    icon_font_requested: bool,
    /// How many times the window was (re)placed; lets tests see display-change handling.
    placements: u32,
    update_state: UpdateState,
    /// The last manual check found nothing newer.
    up_to_date: bool,
    /// When the next scheduled update check is due.
    next_check: Instant,
    /// Scheduled checks or downloads that failed in a row (sets the retry delay).
    update_failures: u32,
    /// The "ready" peek waits for a streaming reply to finish.
    update_peek_pending: bool,
    /// The coding tools' usage, last read when the Usage page opened or Refresh was pressed.
    usage: Option<usage::Snapshot>,
    usage_loading: bool,
    /// To-dos, reminders, notes, habits and focus.
    companion: companion::State,
    dictation: dictation::State,
    /// What's playing and the volume, as Windows last reported.
    now_playing: platform::NowPlaying,
    /// The Music UI's springs, decoded art and seek drag.
    music: media::Fx,
    /// The open notch's slides (Now, Music, Controls) and which panel is showing.
    slides: slides::State,
    /// Recent notifications and the icon tile each one gets (see `live::Notice`).
    notices: Vec<(String, live::Notice)>,
    /// "Hey bloop" listening.
    wake: wake::State,
    /// Bloop's voice overlay (after "Hey bloop").
    talk: talk::State,
    /// Reads the usage files; replaced in tests.
    usage_reader: fn() -> usage::Snapshot,
    /// Starts the downloaded installer; replaced in tests.
    installer_launcher: fn(&std::path::Path) -> Result<(), String>,
    /// A newer release this copy can't install itself (Linux, not a writable AppImage).
    release_page: Option<Version>,
    can_self_update: fn() -> bool,
    /// The notch window.
    window: Option<window::Id>,
    /// The decorated app window, while it is open.
    app_window: Option<window::Id>,
    /// How this process was started; decides which windows open once the config loads.
    launch: Launch,
    controller: Option<platform::Controller>,
    request_id: u64,
    request: Option<iced::task::Handle>,
    db_path: Option<PathBuf>,
    storage_disabled: bool,
    saving: bool,
    quitting: bool,
    born: Instant,
    now: Instant,
    last_activity: Instant,
    blink_until: Option<Instant>,
    /// A short-lived mood (mood, started, ends) triggered by an event.
    reaction: Option<(Mood, Instant, Instant)>,
    /// First-launch setup in progress (shown in the open panel).
    onboarding: Option<Onboarding>,
    detection: Detection,
    autostart: bool,
    autostart_error: String,
    /// Key typed in Settings or setup, saved on Save / Finish; never stored in the config.
    key_draft: String,
    key_status: KeySource,
    chatgpt: AccountStatus,
    chatgpt_busy: bool,
    chatgpt_cancel: Option<tokio::sync::oneshot::Sender<()>>,
    chatgpt_notice: String,
    chatgpt_models: Vec<ChatGptModel>,
    /// Windows' app theme, used when the theme follows the system.
    system_light: bool,
    /// The drawn theme in percent, 0 dark to 100 light. It springs toward the chosen theme
    /// so colours crossfade on a switch (see [`Island::theme_blend`]).
    theme_mix: Spring,
}

/// Stiffness of the theme crossfade: critically damped, it is 95 % there after about
/// 0.27 s and settles in about 0.43 s.
const THEME_STIFFNESS: f32 = 300.0;
/// How small the theme toggle's glyph gets halfway through a switch, where sun and moon swap.
const THEME_POP: f32 = 0.45;

impl Island {
    pub fn new(launch: Launch) -> (Self, Task<Message>) {
        let path = storage::data_path();
        let load_path = path.clone();
        let mut state = Self {
            config: Config::default(),
            draft_config: Config::default(),
            instructions_editor: text_editor::Content::new(),
            turns: Vec::new(),
            replies: Vec::new(),
            reveal: None,
            after_reveal: None,
            copied: None,
            copy_generation: 0,
            fx: chat_motion::ChatMotion::default(),
            input: String::new(),
            editing: false,
            recall: None,
            status: String::new(),
            desktop_warning: String::new(),
            recording: None,
            system_shortcuts: Vec::new(),
            desktop_notes: Vec::new(),
            storage_warning: String::new(),
            loading: true,
            presence: Presence::new(),
            page: AppPage::Home,
            chat: Chat {
                id: model::new_chat_id(0),
                ..Chat::default()
            },
            chats: Vec::new(),
            attachment: None,
            chat_query: String::new(),
            chat_hits: None,
            search_id: 0,
            search_running: None,
            search_ready: false,
            renaming: None,
            confirm_delete: None,
            deleting: std::collections::HashSet::new(),
            jobs: std::collections::VecDeque::new(),
            failed_saves: std::collections::HashMap::new(),
            install_after_save: false,
            opening: None,
            legacy_key: false,
            chats_notice: String::new(),
            profile_edit: ProfileEdit::Default,
            profile_name: String::new(),
            confirm_profile_delete: None,
            connection: None,
            testing: None,
            test_id: 0,
            spring: SizeSpring::new(SLIVER.width, SLIVER.height),
            growing: false,
            last_frame: None,
            region: None,
            region_cuts: 0,
            work_height: None,
            follow: Follow::default(),
            frame_log: Vec::new(),
            system_reduce: platform::reduce_motion_system(),
            icons_ready: false,
            icon_font_requested: false,
            placements: 0,
            update_state: UpdateState::Idle,
            up_to_date: false,
            next_check: Instant::now() + Duration::from_secs(30),
            update_failures: 0,
            update_peek_pending: false,
            usage: None,
            usage_loading: false,
            companion: companion::State::default(),
            dictation: dictation::State::default(),
            now_playing: platform::NowPlaying::default(),
            music: media::Fx::default(),
            notices: Vec::new(),
            slides: slides::State::default(),
            wake: wake::State::default(),
            talk: talk::State::default(),
            usage_reader: usage::read,
            installer_launcher: platform::launch_installer,
            release_page: None,
            can_self_update: platform::can_self_update,
            window: None,
            app_window: None,
            launch,
            controller: None,
            request_id: 0,
            request: None,
            db_path: path.ok(),
            storage_disabled: false,
            saving: false,
            quitting: false,
            born: Instant::now(),
            now: Instant::now(),
            last_activity: Instant::now(),
            blink_until: None,
            reaction: None,
            onboarding: None,
            detection: Detection::Checking,
            autostart: false,
            autostart_error: String::new(),
            key_draft: String::new(),
            key_status: KeySource::None,
            chatgpt: AccountStatus::default(),
            chatgpt_busy: true,
            chatgpt_cancel: None,
            chatgpt_notice: String::new(),
            chatgpt_models: Vec::new(),
            system_light: platform::light_theme_system(),
            theme_mix: Spring::new(0.0),
        };
        state.theme_mix = Spring::new(state.theme_goal());
        // The startup load counts as the companion's running operation (see its queue).
        state.companion.running = true;
        let companion_load = companion::load(state.db_path.clone());
        (
            state,
            Task::batch([
                Task::perform(
                    async move {
                        let path = load_path?;
                        tokio::task::spawn_blocking(move || storage::load(&path))
                            .await
                            .map_err(|e| e.to_string())?
                    },
                    |result| Message::Loaded(Box::new(result)),
                ),
                Task::perform(chatgpt::status(), Message::ChatGptLoaded),
                companion_load,
            ]),
        )
    }

    /// The theme chosen right now (Light, Dark, or Windows' when following it).
    pub fn light_target(&self) -> bool {
        match self.config.theme {
            ThemeChoice::Light => true,
            ThemeChoice::Dark => false,
            ThemeChoice::System => self.system_light,
        }
    }

    /// Whether the drawn theme is light: it flips halfway through a crossfade, for the
    /// choices that can't blend (glyphs, the base palette).
    pub fn light(&self) -> bool {
        self.theme_blend() >= 0.5
    }

    /// How light the drawn theme is, 0 dark to 1 light; between them during a switch.
    pub fn theme_blend(&self) -> f32 {
        (self.theme_mix.value / 100.0).clamp(0.0, 1.0)
    }

    fn theme_goal(&self) -> f32 {
        if self.light_target() { 100.0 } else { 0.0 }
    }

    /// The theme crossfade still has frames to draw.
    fn theme_moving(&self) -> bool {
        self.theme_mix.value != self.theme_mix.target || self.theme_mix.velocity != 0.0
    }

    /// Points the theme crossfade at the chosen theme after anything that could change it
    /// (the toggle, Settings, setup, Windows' own switch). Reduce motion jumps there.
    fn sync_theme(&mut self) {
        let goal = self.theme_goal();
        if self.reduce_motion() {
            if self.theme_mix.value != goal || self.theme_mix.target != goal {
                self.theme_mix = Spring::new(goal);
            }
            return;
        }
        if self.theme_mix.target != goal {
            self.theme_mix.target = goal;
            // Bloop blinks as the lights change.
            if self.config.mascot && self.mood() != Mood::Sleepy {
                self.blink_until = Some(Instant::now() + Duration::from_millis(140));
            }
        }
    }

    /// The notch's inset surface (tabs, tiles, chips), blended with the theme.
    fn surface(&self) -> iced::Color {
        style::blend(
            style::notch_surface(false),
            style::notch_surface(true),
            self.theme_blend(),
        )
    }

    /// The raised fill behind the selected tab, blended with the theme.
    fn raised(&self) -> iced::Color {
        style::blend(
            style::notch_raised(false),
            style::notch_raised(true),
            self.theme_blend(),
        )
    }

    /// Scale of the theme toggle's glyph: 1 at rest, dipping to [`THEME_POP`] halfway
    /// through a switch, where the sun and moon swap.
    fn theme_pop(&self) -> f32 {
        let p = self.theme_blend();
        1.0 - (1.0 - THEME_POP) * 4.0 * p * (1.0 - p)
    }
    pub fn title(&self, id: window::Id) -> String {
        #[cfg(target_os = "linux")]
        if self.window == Some(id) {
            return NOTCH_TITLE.into();
        }
        let _ = id;
        "bloop".into()
    }

    /// Both windows share one theme.
    pub fn theme(&self, _id: window::Id) -> Theme {
        let light = self.light();
        let t = self.tokens();
        Theme::custom(
            if light { "bloop light" } else { "bloop dark" },
            iced::theme::Palette {
                background: t.background,
                text: t.foreground,
                primary: t.primary,
                danger: t.destructive,
                ..if light {
                    iced::theme::Palette::LIGHT
                } else {
                    iced::theme::Palette::DARK
                }
            },
        )
    }

    /// The theme's colours, crossfading while the theme switches.
    pub fn tokens(&self) -> Tokens {
        let accent = self.config.accent;
        Tokens::lerp(
            Tokens::with_accent(false, accent),
            Tokens::with_accent(true, accent),
            self.theme_blend(),
        )
    }

    /// What the mascot should be feeling right now.
    fn mood(&self) -> Mood {
        if let Some((mood, _, until)) = self.reaction
            && self.now < until
        {
            return mood;
        }
        if self.request.is_some() || self.reveal.is_some() {
            return if self.shown_last().is_empty() {
                Mood::Thinking
            } else {
                Mood::Talking
            };
        }
        if !self.is_open() && self.now.saturating_duration_since(self.last_activity) >= NAP_AFTER {
            return Mood::Sleepy;
        }
        if self.is_open() && !self.input.is_empty() {
            return Mood::Typing;
        }
        Mood::Idle
    }

    /// Up fills an empty prompt with this chat's last prompt, then earlier ones; Down walks
    /// back and finally clears it. Only while nothing else uses the prompt. True if it changed.
    fn recall(&mut self, up: bool) -> bool {
        let idle =
            self.is_open() && self.request.is_none() && !self.editing && self.attachment.is_none();
        let current = self.recall.filter(|&i| i < self.turns.len());
        if !idle || (current.is_none() && (!up || !self.input.is_empty())) {
            return false;
        }
        let next = match (current, up) {
            (None, _) => self.turns.len().checked_sub(1),
            (Some(i), true) => Some(i.saturating_sub(1)),
            (Some(i), false) => Some(i + 1).filter(|&n| n < self.turns.len()),
        };
        match next {
            Some(i) => self.input = self.turns[i].user.clone(),
            None => self.input.clear(),
        }
        self.recall = next;
        true
    }

    fn is_open(&self) -> bool {
        self.presence.state() == State::Open
    }

    fn react(&mut self, mood: Mood, seconds: f32) {
        let now = Instant::now();
        self.now = now;
        self.reaction = Some((mood, now, now + Duration::from_secs_f32(seconds)));
    }

    fn mascot(&self, size: f32) -> Element<'_, Message> {
        if !self.config.mascot {
            return Space::new().width(0).into();
        }
        let mood = self.mood();
        let since = self.reaction_age(mood);
        let blink = self.blink_until.is_some_and(|until| self.now < until);
        self.draw_mascot(mood, since, blink, size)
    }

    /// Seconds since Bloop started reacting with `mood`, or 0 when it isn't.
    fn reaction_age(&self, mood: Mood) -> f32 {
        self.reaction
            .filter(|(m, ..)| *m == mood)
            .map_or(0.0, |(_, start, _)| {
                self.now.saturating_duration_since(start).as_secs_f32()
            })
    }

    fn draw_mascot(&self, mood: Mood, since: f32, blink: bool, size: f32) -> Element<'_, Message> {
        let t = self.tokens();
        canvas(Mascot {
            mood,
            t: self.now.saturating_duration_since(self.born).as_secs_f32(),
            since,
            blink,
            body: t.foreground,
            face: t.background,
            blush: self.config.accent.rgb().map(|_| t.primary),
            look: self.config.look,
        })
        .width(size)
        .height(size)
        .into()
    }

    /// How the little Bloop beside a reply looks: thinking until text appears, talking
    /// while it types out, then reacting (happy, laughing or mad). It keeps that face
    /// until the chat goes quiet; older replies have dozed off.
    fn reply_mood(&self, index: usize) -> (Mood, f32) {
        // Far past any one-shot motion, so a settled face stands still.
        const SETTLED: f32 = 60.0;
        let Some(turn) = self.turns.get(index) else {
            return (Mood::Sleepy, SETTLED);
        };
        if index + 1 != self.turns.len() {
            return (Mood::Sleepy, SETTLED);
        }
        if self.request.is_some() || self.reveal.is_some() {
            let mood = if self.shown(index).is_empty() {
                Mood::Thinking
            } else {
                Mood::Talking
            };
            return (mood, 0.0);
        }
        if let Some((mood @ (Mood::Happy | Mood::Laughing | Mood::Mad), _, until)) = self.reaction
            && self.now < until
        {
            return (mood, self.reaction_age(mood));
        }
        if self.now.saturating_duration_since(self.last_activity) >= NAP_AFTER {
            return (Mood::Sleepy, SETTLED);
        }
        let mood = Mood::for_reply(&turn.user, &turn.assistant, turn.complete);
        (mood, SETTLED)
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut events = vec![
            Subscription::run(platform::events).map(Message::Platform),
            Subscription::run(platform::open_requests).map(|request| match request {
                bloop::launch::Request::Open => Message::OpenWindow,
                bloop::launch::Request::Toggle => Message::Toggle,
                bloop::launch::Request::Ask => Message::AskClipboard,
            }),
            window::close_requests().map(Message::CloseRequested),
            window::close_events().map(Message::WindowClosed),
            iced::event::listen_with(|event, status, id| match event {
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                    ..
                }) if status == iced::event::Status::Ignored => Some(Message::Escape(id)),
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key:
                        iced::keyboard::Key::Named(
                            key @ (iced::keyboard::key::Named::ArrowUp
                            | iced::keyboard::key::Named::ArrowDown),
                        ),
                    modifiers,
                    ..
                }) if status == iced::event::Status::Ignored && modifiers.is_empty() => Some(
                    Message::Recall(id, key == iced::keyboard::key::Named::ArrowUp),
                ),
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key:
                        iced::keyboard::Key::Named(
                            key @ (iced::keyboard::key::Named::ArrowLeft
                            | iced::keyboard::key::Named::ArrowRight),
                        ),
                    modifiers,
                    ..
                }) if status == iced::event::Status::Ignored && modifiers.is_empty() => {
                    Some(Message::SlideKey(
                        id,
                        if key == iced::keyboard::key::Named::ArrowLeft {
                            -1
                        } else {
                            1
                        },
                    ))
                }
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key: iced::keyboard::Key::Character(c),
                    modifiers,
                    ..
                }) if c.as_str().eq_ignore_ascii_case("n")
                    && modifiers == iced::keyboard::Modifiers::COMMAND =>
                {
                    Some(Message::NewChatKey(id))
                }
                iced::Event::Mouse(iced::mouse::Event::CursorEntered) => {
                    Some(Message::Cursor(id, true))
                }
                iced::Event::Mouse(iced::mouse::Event::CursorLeft) => {
                    Some(Message::Cursor(id, false))
                }
                iced::Event::Window(window::Event::Focused) => Some(Message::Focus(id, true)),
                iced::Event::Window(window::Event::Unfocused) => Some(Message::Focus(id, false)),
                _ => None,
            }),
        ];
        if self.recording.is_some() && self.app_window.is_some() {
            // Only while recording, so ordinary typing never wakes this listener.
            events.push(iced::event::listen_with(|event, _, id| match event {
                iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                    key,
                    physical_key,
                    modifiers,
                    repeat: false,
                    ..
                }) => Some(Message::RecordKey(
                    id,
                    RecordInput::Press(key, physical_key, modifiers),
                )),
                iced::Event::Keyboard(iced::keyboard::Event::ModifiersChanged(modifiers)) => {
                    Some(Message::RecordKey(id, RecordInput::Modifiers(modifiers)))
                }
                _ => None,
            }));
        }
        if self.presence.next_deadline().is_some() {
            events.push(iced::time::every(Duration::from_millis(50)).map(Message::Deadline));
        }
        if !self.is_open() {
            events.push(iced::time::every(Duration::from_secs(2)).map(|_| Message::FullscreenPoll));
        }
        if self.config.auto_update {
            events.push(iced::time::every(Duration::from_secs(15)).map(Message::UpdateTick));
        }
        if self.clock_ticking() {
            events.push(
                iced::time::every(Duration::from_secs(1))
                    .map(|_| Message::Slides(slides::Action::Clock)),
            );
        }
        if self.progress_ticking() {
            events.push(
                iced::time::every(media::PROGRESS_TICK)
                    .map(|_| Message::Music(media::Action::Tick)),
            );
        }
        if self.moving() {
            // Redraw-synced frames, only while the notch or its tabs move.
            events.push(window::frames().map(Message::Frame));
        }
        // The voice overlay animates Bloop whatever the notch is doing.
        let live = self.live_animating() || self.talk.visible();
        if live || self.needs_mascot_clock() {
            let blinking = self.blink_until.is_some_and(|until| self.now < until);
            if live || self.mood().animated() || blinking {
                events.push(iced::time::every(Duration::from_millis(33)).map(Message::Tick));
            } else {
                // At rest: one cheap wake-up every few seconds for a blink / nap check.
                events.push(iced::time::every(Duration::from_millis(3700)).map(Message::Blink));
            }
        }
        Subscription::batch(events)
    }

    fn needs_mascot_clock(&self) -> bool {
        // The sliver draws no mascot. A hidden reply still needs its reveal ticks.
        self.presence.shape() != Shape::Sliver || self.app_window.is_some() || self.reveal.is_some()
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let task = self.handle(message);
        self.sync_theme();
        self.sync_chat_motion();
        task
    }

    /// Points the send button's spring at what the composer now shows; under reduce
    /// motion every chat effect is at its end at once, so no frame is ever asked for.
    fn sync_chat_motion(&mut self) {
        let stop = self.request.is_some();
        let shown = stop || !self.input.trim().is_empty() || self.attachment.is_some();
        self.fx.set_send(shown, stop);
        if self.reduce_motion() {
            self.fx.snap();
        }
    }

    fn handle(&mut self, message: Message) -> Task<Message> {
        if self.quitting
            && !matches!(
                message,
                Message::JobDone(_)
                    | Message::Frame(_)
                    | Message::Companion(companion::Action::Loaded(_))
            )
        {
            return Task::none();
        }
        if !matches!(
            message,
            Message::Tick(_)
                | Message::Blink(_)
                | Message::Frame(_)
                | Message::Scrolled(_)
                | Message::WorkArea(..)
                | Message::JobDone(_)
                | Message::UsageLoaded(_)
                | Message::Deadline(_)
                | Message::FullscreenPoll
                | Message::Focus(..)
                | Message::Music(media::Action::Tick)
                // Players report on their own, some every few seconds.
                | Message::Platform(platform::Event::Media(_))
        ) {
            self.last_activity = Instant::now();
            self.now = self.last_activity;
        }
        match message {
            Message::Window(id) => {
                self.window = id;
                let place = self.place_window(platform::Target::Current);
                // Debug builds: `BLOOP_DEBUG_SLIDE=<n>` opens slide n, for screenshots without
                // driving the desktop.
                #[cfg(debug_assertions)]
                if let Some(slide) = std::env::var("BLOOP_DEBUG_SLIDE")
                    .ok()
                    .and_then(|v| v.parse::<usize>().ok())
                {
                    self.slides.go_to(slide, false);
                    let open = self.present(Event::Shortcut);
                    let panel = self.set_panel(slides::Panel::Slides);
                    return Task::batch([place, open, panel]);
                }
                // `BLOOP_DEBUG_SLIDE=chat` opens the chat panel instead.
                #[cfg(debug_assertions)]
                if std::env::var("BLOOP_DEBUG_SLIDE").is_ok_and(|v| v == "chat") {
                    let open = self.present(Event::Shortcut);
                    return Task::batch([place, open]);
                }
                // `BLOOP_DEBUG_TALK=listening|heard|thinking|reply|oops` shows the voice overlay.
                #[cfg(debug_assertions)]
                if let Ok(phase) = std::env::var("BLOOP_DEBUG_TALK") {
                    return Task::batch([place, self.debug_talk(&phase)]);
                }
                return place;
            }
            Message::NotchPrepared(id) => {
                // Presence may have hidden the notch (a fullscreen app) while it was prepared.
                if self.window == Some(id) && self.presence.state() != State::Hidden {
                    return window::set_mode(id, window::Mode::Windowed);
                }
            }
            Message::Tick(now) => {
                self.now = now;
                self.sample_level();
                if self.reaction.is_some_and(|(_, _, until)| now >= until) {
                    self.reaction = None;
                }
                if self.blink_until.is_some_and(|until| now >= until) {
                    self.blink_until = None;
                }
                let talk = self.talk_tick();
                if self.reveal.is_some() {
                    self.advance_reveal();
                    return Task::batch([self.scroll(), talk]);
                }
                return talk;
            }
            Message::Blink(now) => {
                self.now = now;
                if self.mood() != Mood::Sleepy {
                    self.blink_until = Some(now + Duration::from_millis(140));
                }
            }
            Message::Loaded(result) => {
                self.loading = false;
                match *result {
                    Ok(loaded) => {
                        self.config = loaded.config.clone();
                        self.draft_config = loaded.config;
                        // The saved theme shows at once; only a switch crossfades.
                        self.theme_mix = Spring::new(self.theme_goal());
                        if let Some(warning) = loaded.warning {
                            self.chats_notice = warning;
                        }
                        self.instructions_editor =
                            text_editor::Content::with_text(&self.draft_config.instructions);
                        self.chats = loaded.chats;
                        match loaded.current {
                            Some((chat, turns)) => {
                                self.chat = chat;
                                self.turns = turns;
                                self.recall = None;
                                // An empty chat left on a deleted profile (older bloop).
                                if self.turns.is_empty() {
                                    self.chat.profile = self.usable_profile(self.chat.profile);
                                }
                            }
                            None => {
                                self.start_chat(self.config.default_profile());
                            }
                        }
                        self.sync_replies();
                    }
                    Err(error) => {
                        self.storage_disabled = true;
                        self.storage_warning =
                            format!("Storage unavailable; changes will not be saved: {error}");
                    }
                }
                self.apply_shortcuts();
                self.presence
                    .set_hover_delay(Duration::from_millis(self.config.hover_delay_ms.into()));
                let cache = self.updates_dir().map_or_else(Task::none, |dir| {
                    Task::perform(
                        async move {
                            tokio::task::spawn_blocking(move || {
                                update::ready(&dir, &Version::current())
                            })
                            .await
                            .ok()
                            .flatten()
                        },
                        Message::UpdateCacheChecked,
                    )
                });
                let layout = self.relayout(false);
                // First-run setup lives in the app window; the notch appears when it ends.
                let (notch, windows) = match startup(self.launch, self.config.onboarded) {
                    Startup::NotchOnly => (self.open_notch(), Task::none()),
                    Startup::Dashboard => (self.open_notch(), self.open_app_window()),
                    Startup::Onboarding => (Task::none(), self.start_setup()),
                };
                return Task::batch([layout, notch, windows, cache]);
            }
            Message::JobDone(done) => return self.job_done(done),
            Message::Platform(event) => match event {
                platform::Event::Ready(controller) => {
                    self.controller = Some(controller);
                    self.apply_shortcuts();
                }
                platform::Event::Toggle => return self.update(Message::Toggle),
                platform::Event::Ask => return self.update(Message::AskClipboard),
                platform::Event::Media(now) => {
                    self.media_report(now);
                    // Music playing pauses "Hey bloop" (lyrics aren't requests).
                    self.sync_wake_pause();
                }
                platform::Event::Dictate { prompt, pressed } => {
                    return self.update(Message::Dictation(dictation::Action::Hotkey {
                        prompt,
                        pressed,
                    }));
                }
                platform::Event::Settings => return self.update(Message::OpenWindow),
                platform::Event::Quit => return self.update(Message::Quit),
                platform::Event::Warning(error) => self.desktop_warning = error,
                platform::Event::ShortcutApplied => self.desktop_warning.clear(),
                platform::Event::ShortcutsManagedBySystem(list) => self.system_shortcuts = list,
                platform::Event::Note(note) => {
                    if !self.desktop_notes.contains(&note) {
                        self.desktop_notes.push(note);
                    }
                }
            },
            Message::CopyTilingRule(rule) => return iced::clipboard::write(rule),
            Message::DismissTilingRule => {
                self.config.tiling_rule_dismissed = true;
                self.draft_config.tiling_rule_dismissed = true;
                return self.persist();
            }
            // No notch yet (first-run setup): the shortcut brings the setup window forward.
            Message::Toggle if self.window.is_none() => return self.open_app_window(),
            Message::Toggle => return self.present(Event::Shortcut),
            Message::OpenClick => {
                let ready_peek = self
                    .ready_text()
                    .is_some_and(|text| self.presence.message() == Some(text.as_str()));
                if self.presence.state() == State::Peek && ready_peek {
                    return self.update(Message::InstallUpdate);
                }
                return self.present(Event::Click);
            }
            // Only the notch drives presence; the app window's pointer, focus and keys are its own.
            Message::Cursor(id, _) | Message::Focus(id, _) | Message::Escape(id)
                if self.window != Some(id) => {}
            Message::Cursor(_, true) => return self.present(Event::CursorEntered),
            Message::Cursor(_, false) => return self.present(Event::CursorLeft),
            Message::Focus(_, true) => {}
            Message::Focus(_, false) => {
                // Debug builds: `BLOOP_DEBUG_PIN=1` keeps a debug-opened notch open, since a
                // background launch can't take the foreground and would close at once.
                #[cfg(debug_assertions)]
                if std::env::var_os("BLOOP_DEBUG_PIN").is_some() {
                    return Task::none();
                }
                return self.present(Event::FocusLost);
            }
            Message::OpenWindow => {
                let day = self.refresh_companion_day();
                return Task::batch([self.open_app_window(), day]);
            }
            Message::CloseRequested(id) => {
                if self.app_window == Some(id) {
                    self.app_window = None;
                    self.recording = None;
                    let close = window::close(id);
                    if self.onboarding.take().is_some() {
                        // Setup stays pending (`onboarded` is still false); the notch takes over.
                        let dismiss = self.present(Event::Dismiss);
                        return Task::batch([close, dismiss, self.open_notch()]);
                    }
                    return close;
                }
                if self.window == Some(id) {
                    return self.update(Message::Quit);
                }
            }
            Message::WindowClosed(id) => {
                if self.dictation.bubble == Some(id) {
                    self.dictation.bubble = None;
                    self.dictation.bubble_shown = false;
                    self.dictation.bubble_ready = false;
                    return Task::none();
                }
                if self.talk.closed(id) {
                    return Task::none();
                }
                if self.app_window == Some(id) {
                    self.app_window = None;
                    self.recording = None;
                }
                if self.window == Some(id) {
                    self.window = None;
                    return Task::none();
                }
                // Iced has already dropped the app window's surface and renderer.
                #[cfg(windows)]
                if self.app_window.is_none()
                    && self.window.is_some()
                    && self.presence.shape() == Shape::Sliver
                    && !self.animating()
                    && self.request.is_none()
                    && self.reveal.is_none()
                {
                    return Task::future(async { platform::optimize_idle_heaps() }).discard();
                }
            }
            Message::Deadline(now) => return self.present_at(Event::Tick, now),
            Message::FullscreenPoll => {
                let present = self.present(Event::Fullscreen(platform::fullscreen_active()));
                // Also starts "Hey bloop" shortly after launch when it's switched on.
                return Task::batch([present, self.sync_wake()]);
            }
            Message::PeekTest => {
                // Close the panel first so the peek is visible on its own.
                let close = self.present(Event::Dismiss);
                let peek = self.present(Event::Peek("Hi! This is a peek.".into()));
                return Task::batch([close, peek]);
            }
            Message::Scrolled(viewport) => self.follow.on_scroll(
                viewport.absolute_offset().y,
                viewport.bounds().height,
                viewport.content_bounds().height,
            ),
            Message::WorkArea(placement, height) => {
                // A stale answer (a newer placement since), or a placement that didn't land:
                // keep the last height a placement confirmed.
                if placement != self.placements || height.is_none() || height == self.work_height {
                    return Task::none();
                }
                // The open panel never reaches past the taskbar on a short or scaled screen.
                self.work_height = height;
                self.retarget(self.presence.shape(), Instant::now());
                self.region = None;
                return self.update_region();
            }
            Message::Frame(now) => {
                if !self.moving() {
                    self.last_frame = None;
                    return Task::none();
                }
                let dt = self.last_frame.map_or(1.0 / 60.0, |last| {
                    now.saturating_duration_since(last).as_secs_f32()
                });
                self.last_frame = Some(now);
                if self.reduce_motion() {
                    self.slides.snap();
                    self.music.snap();
                    self.theme_mix.snap();
                    self.fx.snap();
                } else {
                    self.slides.step(dt);
                    self.music.step(dt);
                    self.theme_mix.step(THEME_STIFFNESS, motion::CRITICAL, dt);
                    self.fx.step(dt);
                }
                if !self.animating() {
                    if !self.slides.moving()
                        && !self.music.moving()
                        && !self.theme_moving()
                        && !self.fx.moving()
                    {
                        self.last_frame = None;
                    }
                    return Task::none();
                }
                if self.reduce_motion() {
                    self.spring.snap();
                } else {
                    let zeta = if self.growing {
                        self.config.motion.bounce()
                    } else {
                        motion::CRITICAL
                    };
                    self.spring.step(self.config.motion.stiffness(), zeta, dt);
                }
                if std::env::var_os("BLOOP_FRAME_LOG").is_some() {
                    self.frame_log.push(dt);
                }
                if !self.animating() {
                    // The last frame before the snap can round to the same whole pixels while
                    // still a fraction short, which is a device pixel or two at 150-200 %:
                    // cut the region to the exact final outline.
                    self.region = None;
                }
                let region = self.update_region();
                if self.animating() {
                    return region;
                }
                self.last_frame = None;
                self.write_frame_log();
                if self.is_open() {
                    return Task::batch([region, widget::operation::focus("prompt")]);
                }
                return region;
            }
            Message::Input(value) => {
                if value.len() <= MAX_PROMPT {
                    self.input = value;
                    self.recall = None;
                }
            }
            Message::SlideKey(id, step) => {
                if self.window == Some(id)
                    && self.is_open()
                    && self.slides.panel == slides::Panel::Slides
                {
                    return self.slides_action(slides::Action::Step(step));
                }
            }
            Message::Recall(id, up) => {
                if self.window == Some(id) && self.recall(up) {
                    return widget::operation::move_cursor_to_end("prompt");
                }
            }
            Message::Suggest(prompt) => {
                self.input = prompt.into();
                return self.update(Message::Send);
            }
            Message::Send => {
                if self.loading
                    || self.quitting
                    || self.request.is_some()
                    || (self.input.trim().is_empty() && self.attachment.is_none())
                {
                    return Task::none();
                }
                if self.attachment.is_none() && !self.editing {
                    let command = bloop::companion::parse_command(
                        &self.input,
                        model::unix_seconds(),
                        platform::utc_offset_secs(),
                    );
                    if let Some(command) = command {
                        self.input.clear();
                        return self.run_command(command);
                    }
                }
                let prompt = match &self.attachment {
                    Some((text, _)) => model::with_attachment(&self.input, text),
                    None => self.input.trim().to_owned(),
                };
                if prompt.len() > MAX_PROMPT {
                    self.status = "Your question and the clipboard text are too long together (8 KB at most). Shorten the question or remove the clipboard text.".into();
                    return Task::none();
                }
                return self.send_prompt(prompt, self.editing);
            }
            Message::Retry => {
                if self.request.is_some() || self.loading || self.quitting {
                    return Task::none();
                }
                let Some(prompt) = self.turns.last().map(|t| t.user.clone()) else {
                    return Task::none();
                };
                let task = self.send_prompt(prompt, true);
                // The same words again: the bubble stays put; only the new reply rises.
                self.fx.bubble = None;
                return task;
            }
            Message::EditLast => {
                if self.request.is_some() || self.loading {
                    return Task::none();
                }
                if let Some(prompt) = self.turns.last().map(|t| t.user.clone()) {
                    self.finish_reveal();
                    self.input = prompt;
                    self.editing = true;
                    return widget::operation::focus("prompt");
                }
            }
            Message::CancelEdit => {
                self.editing = false;
                self.input.clear();
            }
            Message::Chunk(id, event) if id == self.request_id && self.request.is_some() => {
                if let StreamEvent::Delta(delta) = event {
                    if let Some(turn) = self.turns.last_mut() {
                        turn.assistant.push_str(&delta);
                    }
                    let started = self.shown_last().is_empty();
                    if self.reveal == Some(0) {
                        // Show the first characters straight away; ticks type out the rest.
                        self.advance_reveal();
                    }
                    self.sync_replies();
                    if started && !self.shown_last().is_empty() && !self.reduce_motion() {
                        self.fx
                            .reply_started(self.chat.id, self.turns.len().saturating_sub(1));
                    }
                    return self.scroll();
                }
            }
            Message::Finished(id, result) if id == self.request_id && self.request.is_some() => {
                self.request = None;
                if let Some(turn) = self.turns.last_mut() {
                    turn.assistant.shrink_to_fit();
                }
                let mut presence = self.present(Event::Busy(false));
                match result {
                    Ok(()) => {
                        let mut mood = Mood::Happy;
                        if let Some(turn) = self.turns.last_mut() {
                            turn.complete = true;
                            mood = Mood::for_reply(&turn.user, &turn.assistant, true);
                        }
                        // Bloop reacts once the text has finished typing out.
                        self.after_reveal = Some(mood);
                        self.advance_reveal();
                    }
                    Err(error) => {
                        self.status = error;
                        self.finish_reveal();
                        self.react(Mood::Mad, 2.0);
                        self.shake_last();
                        let failed = self.notify(live::Notice::Error, "Reply failed".into());
                        presence = Task::batch([presence, failed]);
                    }
                }
                self.touch_chat();
                let update = self.peek_update_if_pending();
                return Task::batch([self.persist(), self.scroll(), presence, update]);
            }
            Message::Chunk(..) | Message::Finished(..) => {}
            Message::CopyCode(code) => {
                if self.copied.as_deref() != Some(code.as_str()) && !self.reduce_motion() {
                    self.fx.copy_swapped(&code);
                }
                self.copied = Some(code.clone());
                self.copy_generation += 1;
                let generation = self.copy_generation;
                let expire =
                    Task::perform(async { tokio::time::sleep(COPIED_FOR).await }, move |()| {
                        Message::CopyExpired(generation)
                    });
                return Task::batch([iced::clipboard::write(code), expire]);
            }
            Message::CopyExpired(generation) => {
                if generation == self.copy_generation
                    && let Some(copied) = self.copied.take()
                    && !self.reduce_motion()
                {
                    self.fx.copy_swapped(&copied);
                }
            }
            Message::OpenLink(url) => {
                if let Err(error) = platform::open_url(&url) {
                    self.status = error;
                }
            }
            Message::Cancel => {
                if self.request.is_some() {
                    self.shake_last();
                }
                let collapse = self.cancel();
                self.status = "Stopped. Partial reply kept out of model context.".into();
                self.react(Mood::Mad, 1.2);
                let update = self.peek_update_if_pending();
                return Task::batch([self.persist(), collapse.chain(update)]);
            }
            Message::Provider(provider) => {
                if provider == self.draft_config.provider {
                    return Task::none();
                }
                if provider == Provider::ChatGpt || self.draft_config.provider == Provider::ChatGpt
                {
                    self.draft_config.model = if provider == self.config.provider {
                        self.config.model.clone()
                    } else {
                        String::new()
                    };
                }
                self.draft_config.provider = provider;
                self.key_draft.clear();
                self.draft_config.endpoint = if provider == self.config.provider {
                    self.config.endpoint.clone()
                } else {
                    provider.default_endpoint().into()
                };
                self.forget_connection_test();
                self.refresh_key_status();
            }
            Message::Endpoint(value) => {
                let origin = |endpoint: &str| {
                    bloop::config::validate_endpoint(endpoint)
                        .ok()
                        .map(|url| url.origin().ascii_serialization())
                };
                if origin(&value) != origin(&self.draft_config.endpoint) {
                    // A pasted key belongs to the server it was pasted for.
                    self.key_draft.clear();
                }
                self.draft_config.endpoint = value;
                self.forget_connection_test();
                self.refresh_key_status();
            }
            Message::Model(value) => {
                self.draft_config.model = value;
                self.forget_connection_test();
            }
            Message::ChatGptLoaded(result) => {
                self.chatgpt_busy = false;
                match result {
                    Ok(status) => self.chatgpt = status,
                    Err(error) => self.chatgpt_notice = error,
                }
            }
            Message::ChatGptSignIn(new_account) if self.chatgpt_can_manage() => {
                self.chatgpt_busy = true;
                self.chatgpt_notice = "Finish signing in in your browser.".into();
                let (cancel, receive_cancel) = tokio::sync::oneshot::channel();
                self.chatgpt_cancel = Some(cancel);
                return Task::perform(
                    chatgpt::sign_in(platform::open_url, new_account, receive_cancel),
                    Message::ChatGptSignedIn,
                );
            }
            Message::ChatGptCancel => {
                if let Some(cancel) = self.chatgpt_cancel.take() {
                    let _ = cancel.send(());
                }
            }
            Message::ChatGptSignedIn(result) => {
                self.chatgpt_busy = false;
                self.chatgpt_cancel = None;
                match result {
                    Ok(status) => {
                        self.chatgpt = status;
                        self.chatgpt_models.clear();
                        self.chatgpt_notice.clear();
                        if self.chatgpt.plan_enabled {
                            return self.update(Message::ChatGptRefreshModels);
                        }
                    }
                    Err(error) => self.chatgpt_notice = error,
                }
            }
            Message::ChatGptSignOut if self.chatgpt_can_manage() => {
                self.chatgpt_busy = true;
                self.chatgpt_notice = "Signing out of ChatGPT…".into();
                return Task::perform(chatgpt::sign_out(), Message::ChatGptSignedOut);
            }
            Message::ChatGptSignedOut(result) => {
                self.chatgpt_busy = false;
                match result {
                    Ok((status, revoked)) => {
                        self.chatgpt = status;
                        self.chatgpt_models.clear();
                        self.chatgpt_notice = if revoked {
                            "Signed out of ChatGPT.".into()
                        } else {
                            "Signed out of Bloop. Open Manage usage to disconnect Bloop from ChatGPT.".into()
                        };
                    }
                    Err(error) => self.chatgpt_notice = error,
                }
            }
            Message::ChatGptRefreshModels
                if self.chatgpt_can_manage() && self.chatgpt.plan_enabled =>
            {
                self.chatgpt_busy = true;
                self.chatgpt_notice = "Loading available ChatGPT models…".into();
                return Task::perform(
                    async {
                        provider::chatgpt_models()
                            .await
                            .map_err(|error| error.to_string())
                    },
                    Message::ChatGptModels,
                );
            }
            Message::ChatGptModels(result) => {
                self.chatgpt_busy = false;
                match result {
                    Ok(models) => {
                        self.chatgpt_models = models;
                        self.chatgpt_notice = if self.chatgpt_models.is_empty() {
                            "No models are available for this ChatGPT account.".into()
                        } else {
                            String::new()
                        };
                    }
                    Err(error) => self.chatgpt_notice = error,
                }
            }
            Message::ChatGptSignIn(_) | Message::ChatGptSignOut | Message::ChatGptRefreshModels => {
            }
            Message::Shortcut(value) => self.draft_config.shortcut = value,
            Message::RecordShortcut(slot) => return self.toggle_recording(slot),
            Message::RecordKey(id, input) => {
                if self.app_window == Some(id) && self.page == AppPage::Shortcut {
                    return self.record_input(input);
                }
            }
            Message::Instructions(action) => {
                let edited = action.is_edit();
                self.instructions_editor.perform(action);
                if edited {
                    self.draft_config.instructions = self.instructions_editor.text();
                }
            }
            Message::SaveSettings => {
                if self.loading {
                    return Task::none();
                }
                if let Err(error) = self
                    .draft_config
                    .validate()
                    .and_then(|_| platform::validate_shortcut(&self.draft_config.shortcut))
                {
                    self.status = error;
                    self.react(Mood::Oops, 1.2);
                    return Task::none();
                }
                let config = match self.settings_to_save() {
                    Ok(config) => config,
                    Err(error) => {
                        self.status = error;
                        self.react(Mood::Oops, 1.2);
                        return Task::none();
                    }
                };
                if !self.key_draft.trim().is_empty() {
                    if let Err(error) =
                        secrets::set_api_key(&self.draft_config.endpoint, Some(&self.key_draft))
                    {
                        self.status = error;
                        self.react(Mood::Oops, 1.2);
                        return Task::none();
                    }
                    self.key_draft.clear();
                    self.refresh_key_status();
                }
                self.config = config;
                self.saved_profile();
                self.react(Mood::Happy, 1.2);
                self.status.clear();
                self.apply_shortcuts();
                return self.persist();
            }
            Message::Theme => {
                if self.loading {
                    return Task::none();
                }
                self.config.theme = if self.light_target() {
                    ThemeChoice::Dark
                } else {
                    ThemeChoice::Light
                };
                self.draft_config.theme = self.config.theme;
                self.react(Mood::Happy, 0.9);
                return self.persist();
            }
            Message::NewChatKey(id) => {
                if self.window == Some(id) && self.is_open() && self.can_start_new_chat() {
                    return self.update(Message::NewChat);
                }
            }
            Message::NewChat => {
                if self.request.is_none() && !self.loading {
                    self.start_chat(self.config.default_profile());
                    return widget::operation::focus("prompt");
                }
            }
            Message::PickProfile(id) => {
                if self.request.is_some() || self.loading || id == self.chat.profile {
                    return Task::none();
                }
                if self.turns.is_empty() {
                    self.chat.profile = id;
                    self.chat.destination.clear();
                    self.status.clear();
                } else {
                    // A chat keeps its model, so its history never moves to another one.
                    self.start_chat(id);
                }
                return widget::operation::focus("prompt");
            }
            Message::AskClipboard => {
                if self.window.is_none() {
                    return Task::none();
                }
                let chat = self.chat.id;
                let read = iced::clipboard::read().map(move |text| Message::Clipboard(chat, text));
                if self.is_open() {
                    return read;
                }
                return Task::batch([self.present(Event::Shortcut), read]);
            }
            // A late read for a chat that's no longer in the notch is dropped.
            Message::Clipboard(chat, _) if chat != self.chat.id => {}
            Message::Clipboard(_, content) => {
                match content.filter(|text| !text.trim().is_empty()) {
                    Some(text) => {
                        self.attachment = Some(model::clip_attachment(&text));
                        self.status.clear();
                    }
                    None => self.status = "The clipboard has no text to attach.".into(),
                }
                return widget::operation::focus("prompt");
            }
            Message::RemoveAttachment => self.attachment = None,
            Message::ShowChats => {
                self.page = AppPage::Chats;
                let window = self.open_app_window();
                self.page = AppPage::Chats;
                return window;
            }
            Message::Chat(action) => return self.chat_action(action),
            Message::EditProfile(id) => self.edit_profile(id),
            Message::NewProfile => self.new_profile(),
            Message::DeleteProfile(id) => self.confirm_profile_delete = Some(id),
            Message::DeleteProfileCancel => self.confirm_profile_delete = None,
            Message::DeleteProfileConfirm => return self.delete_profile(),
            Message::SetDefaultProfile(id) => return self.set_default_profile(id),
            Message::ProfileName(name) => {
                if name.chars().count() <= 40 {
                    self.profile_name = name;
                }
            }
            Message::AskShortcut(value) => self.draft_config.ask_shortcut = value,
            Message::BindLegacyKey => {
                if let Err(error) = secrets::bind_legacy_key(&self.draft_config.endpoint) {
                    self.status = error;
                }
                self.refresh_key_status();
            }
            Message::TestConnection => {
                self.test_id += 1;
                let id = self.test_id;
                self.testing = Some(id);
                self.connection = None;
                let config = self.draft_config.clone();
                return Task::perform(
                    async move { diagnose::test_connection(&config).await },
                    move |report| Message::Tested(id, report),
                );
            }
            Message::Tested(id, report) => {
                if self.testing == Some(id) {
                    self.testing = None;
                    self.connection = Some(report);
                }
            }
            Message::Quit => {
                let collapse = self.cancel();
                self.quitting = true;
                let save = self.persist();
                if self.idle_storage() {
                    return iced::exit();
                }
                return Task::batch([save, collapse]);
            }
            Message::QuitWithoutSaving => {
                let _ = self.cancel();
                return iced::exit();
            }
            Message::OnboardNext => {
                if let Some(onboarding) = &mut self.onboarding {
                    if onboarding.is_last() {
                        return self.finish_onboarding();
                    }
                    onboarding.next();
                }
            }
            Message::OnboardBack => {
                if let Some(onboarding) = &mut self.onboarding {
                    onboarding.back();
                }
            }
            Message::OnboardSkip => {
                if self.onboarding.is_some() {
                    return self.finish_onboarding();
                }
            }
            Message::Detect => {
                if self.onboarding.is_some() {
                    self.detection = Detection::Checking;
                    if !self.key_draft.trim().is_empty() {
                        // A key pasted for Unsloth is needed before it will list models.
                        let _ = secrets::set_api_key(
                            Provider::Unsloth.default_endpoint(),
                            Some(&self.key_draft),
                        );
                        self.key_draft.clear();
                        self.refresh_key_status();
                    }
                    return Task::perform(setup::detect(), Message::Detected);
                }
            }
            Message::Detected(choices) => {
                if self.onboarding.is_none() {
                    return Task::none();
                }
                if choices.is_empty() {
                    self.detection = Detection::NotFound;
                } else {
                    if self.draft_config.provider != Provider::ChatGpt
                        && let Some(index) = setup::preselect(&choices, &self.draft_config)
                    {
                        let pick = choices[index].clone();
                        self.apply_choice(&pick);
                    }
                    self.detection = Detection::Found(choices);
                }
            }
            Message::PickChoice(choice) => self.apply_choice(&choice),
            Message::ApiKey(value) => self.key_draft = value,
            Message::PasteKey => {
                let provider = self.draft_config.provider;
                let endpoint = self.draft_config.endpoint.clone();
                let profile = self.profile_edit;
                return iced::clipboard::read().map(move |text| {
                    Message::KeyPasted(provider, endpoint.clone(), profile, text)
                });
            }
            Message::KeyPasted(provider, endpoint, profile, value) => {
                // A delayed read must not paste a server's key into another profile.
                if provider == self.draft_config.provider
                    && endpoint == self.draft_config.endpoint
                    && profile == self.profile_edit
                    && matches!(provider, Provider::OpenAi | Provider::Unsloth)
                    && self.key_status != KeySource::Environment
                    && let Some(value) = value
                {
                    self.key_draft = value.trim().to_owned();
                }
            }
            Message::RemoveKey => {
                if let Err(error) = secrets::set_api_key(&self.draft_config.endpoint, None) {
                    self.status = error;
                }
                self.key_draft.clear();
                self.refresh_key_status();
            }
            Message::SetLight(light) => {
                self.config.theme = if light {
                    ThemeChoice::Light
                } else {
                    ThemeChoice::Dark
                };
                self.draft_config.theme = self.config.theme;
            }
            Message::SetAutostart(enable) => match platform::set_autostart(enable) {
                Ok(()) => {
                    self.autostart = enable;
                    self.autostart_error.clear();
                }
                Err(error) => self.autostart_error = error,
            },
            Message::FontLoaded(ok) => self.icons_ready = ok,
            Message::UpdateTick(now) => {
                let idle = matches!(
                    self.update_state,
                    UpdateState::Idle | UpdateState::Failed(_)
                );
                if self.config.auto_update && idle && now >= self.next_check {
                    self.next_check = now + UPDATE_EVERY;
                    return self.update(Message::CheckUpdates { manual: false });
                }
            }
            Message::CheckUpdates { manual } => {
                if matches!(
                    self.update_state,
                    UpdateState::Checking | UpdateState::Downloading(..) | UpdateState::Ready(..)
                ) {
                    return Task::none();
                }
                self.update_state = UpdateState::Checking;
                self.up_to_date = false;
                return Task::perform(
                    async {
                        update::latest(&Version::current())
                            .await
                            .map_err(|e| e.to_string())
                    },
                    move |result| Message::UpdateChecked(manual, result),
                );
            }
            Message::UpdateChecked(manual, result) => match result {
                Ok(Some(release)) if !(self.can_self_update)() => {
                    self.update_failures = 0;
                    self.release_page = Some(release.version);
                    self.update_state = UpdateState::Idle;
                }
                Ok(Some(release)) => return self.start_download(release),
                Ok(None) => {
                    self.update_failures = 0;
                    self.release_page = None;
                    self.update_state = UpdateState::Idle;
                    self.up_to_date = manual;
                }
                Err(error) => {
                    // Scheduled checks fail quietly and try again soon (see `UPDATE_RETRY`).
                    self.update_state = if manual {
                        UpdateState::Failed(format!("Couldn't check for updates: {error}"))
                    } else {
                        UpdateState::Idle
                    };
                    self.retry_update_later(Instant::now());
                }
            },
            Message::UpdateCacheChecked(Some((version, path)))
                if matches!(self.update_state, UpdateState::Idle) =>
            {
                self.update_state = UpdateState::Ready(version, path);
                self.update_peek_pending = true;
                if self.window.is_some() {
                    return self.peek_update_if_pending();
                }
            }
            Message::UpdateCacheChecked(_) => {}
            Message::UpdateProgress(version, percent) => {
                if let UpdateState::Downloading(current, _) = &self.update_state
                    && *current == version
                {
                    self.update_state = UpdateState::Downloading(version, percent);
                }
            }
            Message::UpdateReady(result) => match result {
                Ok((version, path)) => {
                    self.update_failures = 0;
                    self.update_state = UpdateState::Ready(version, path);
                    self.update_peek_pending = true;
                    return self.peek_update_if_pending();
                }
                Err(error) => {
                    self.update_state =
                        UpdateState::Failed(format!("Couldn't download the update: {error}"));
                    self.retry_update_later(Instant::now());
                }
            },
            Message::InstallUpdate => return self.install_update(),
            Message::OpenReleasePage => {
                if let Some(version) = self.release_page
                    && let Err(error) = platform::open_url(&update::release_page(&version))
                {
                    self.update_state = UpdateState::Failed(error);
                }
            }
            Message::SetAutoUpdate(on) => {
                if on {
                    self.next_check = Instant::now();
                }
                return self.apply_live(|c| c.auto_update = on);
            }
            Message::ShowPage(page) => {
                // Leaving the page drops an unfinished recording.
                if page != self.page {
                    self.recording = None;
                }
                let entering_usage = page == AppPage::Usage && page != self.page;
                self.page = page;
                if entering_usage {
                    return self.update(Message::RefreshUsage);
                }
                return self.refresh_companion_day();
            }
            Message::Companion(action) => return self.companion_action(action),
            Message::Dictation(action) => {
                // Dictating pauses "Hey bloop"; a finished model download can start it.
                let task = self.dictation_action(action);
                return Task::batch([task, self.sync_wake()]);
            }
            Message::Wake(action) => return self.wake_action(action),
            Message::Talk(action) => return self.talk_action(action),
            Message::Media(control) => return self.media_control(control),
            Message::Music(action) => return self.music_action(action),
            Message::BubbleOpened(id) => return self.bubble_opened(id),
            Message::Slides(action) => return self.slides_action(action),
            Message::ShowDictationSetup => {
                self.page = AppPage::Dictation;
                let window = self.open_app_window();
                self.page = AppPage::Dictation;
                return window;
            }
            Message::RefreshUsage => {
                if self.usage_loading {
                    return Task::none();
                }
                self.usage_loading = true;
                let read = self.usage_reader;
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(read).await.unwrap_or_else(|e| {
                            usage::Snapshot {
                                codex: Err(e.to_string()),
                                claude: Err(e.to_string()),
                                taken_at: std::time::SystemTime::now(),
                            }
                        })
                    },
                    |snapshot| Message::UsageLoaded(Box::new(snapshot)),
                );
            }
            Message::UsageLoaded(snapshot) => {
                self.usage_loading = false;
                self.usage = Some(*snapshot);
            }
            Message::SetTheme(theme) => return self.apply_live(|c| c.theme = theme),
            Message::SetContext(context) => return self.apply_live(|c| c.context = context),
            Message::SetAccent(accent) => return self.apply_live(|c| c.accent = accent),
            Message::SetFeel(feel) => return self.apply_live(|c| c.motion = feel),
            Message::SetReduceMotion(choice) => {
                return self.apply_live(|c| c.reduce_motion = choice);
            }
            Message::SetMascot(on) => return self.apply_live(|c| c.mascot = on),
            Message::SetLook(look) => {
                self.react(Mood::Happy, 1.6);
                return self.apply_live(move |c| c.look = look);
            }
            Message::ShuffleLook => {
                let seed = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos() as u64)
                    .wrapping_mul(0x9E37_79B9_7F4A_7C15);
                let look = self.config.look.shuffled(seed);
                return self.update(Message::SetLook(look));
            }
            Message::PokeMascot => {
                if self.request.is_none() {
                    self.react(Mood::Laughing, 2.4);
                }
            }
            Message::SetHoverDelay(ms) => {
                if !HOVER_DELAYS_MS.contains(&ms) {
                    return Task::none();
                }
                self.presence
                    .set_hover_delay(Duration::from_millis(ms.into()));
                return self.apply_live(|c| c.hover_delay_ms = ms);
            }
            Message::SetNotchWidth(width) => {
                let save = self.apply_live(|c| c.notch_width = width);
                return Task::batch([save, self.relayout(true)]);
            }
            Message::SetNotchPosition(position) => {
                let save = self.apply_live(|c| c.notch_position = position);
                return Task::batch([save, self.relayout(true)]);
            }
            Message::ShowSetup => {
                self.config.onboarded = false;
                let save = self.persist();
                return Task::batch([save, self.start_setup()]);
            }
            Message::Escape(_) => {
                if self.request.is_some() {
                    return self.update(Message::Cancel);
                }
                if self.editing {
                    return self.update(Message::CancelEdit);
                }
                if self.is_open() {
                    return self.present(Event::Dismiss);
                }
            }
        }
        Task::none()
    }

    /// Shows step one of setup in the app window and starts looking for a model server.
    fn start_setup(&mut self) -> Task<Message> {
        let window = self.open_app_window();
        self.onboarding = Some(Onboarding::new());
        self.draft_config = self.config.clone();
        self.instructions_editor = text_editor::Content::with_text(&self.draft_config.instructions);
        self.autostart = platform::autostart();
        self.autostart_error.clear();
        self.key_draft.clear();
        self.profile_edit = ProfileEdit::Default;
        self.refresh_key_status();
        Task::batch([window, self.update(Message::Detect)])
    }

    /// Ends setup. A valid draft is adopted; an invalid one is dropped so finishing never blocks.
    fn finish_onboarding(&mut self) -> Task<Message> {
        self.onboarding = None;
        if !self.key_draft.trim().is_empty() {
            // Finishing never blocks; a failed save shows in Settings.
            if let Err(error) =
                secrets::set_api_key(&self.draft_config.endpoint, Some(&self.key_draft))
            {
                self.status = error;
            }
            self.key_draft.clear();
        }
        let theme = self.config.theme;
        if storage::validate_config(&self.draft_config)
            .and_then(|_| platform::validate_shortcut(&self.draft_config.shortcut))
            .is_ok()
        {
            self.config = self.draft_config.clone();
            self.apply_shortcuts();
        }
        self.config.theme = theme;
        self.config.onboarded = true;
        self.draft_config = self.config.clone();
        self.instructions_editor = text_editor::Content::with_text(&self.draft_config.instructions);
        self.status.clear();
        self.page = AppPage::Home;
        self.react(Mood::Happy, 1.2);
        let save = self.persist();
        let notch = self.open_notch();
        let close = self.present(Event::Dismiss);
        let peek = self.present(Event::Peek("I'm up here!".into()));
        Task::batch([save, notch, close, peek])
    }

    /// Where replies come from, shown under the prompt: the profile's name once more than
    /// one exists, Local or Cloud, then the provider and model.
    fn badge_text(&self) -> String {
        match self.config.with_profile(self.chat.profile) {
            Some(config) => self.describe_model(&config, Some(self.chat.profile)),
            None => "Profile removed".into(),
        }
    }

    /// "Local · qwen3:4b", "Cloud · ChatGPT · gpt-5", "Work · Cloud · Codex". `profile`
    /// `None` leaves the name out.
    fn describe_model(&self, config: &Config, profile: Option<u32>) -> String {
        let mut parts = Vec::new();
        if !self.config.profiles.is_empty()
            && let Some(name) = profile.and_then(|id| self.config.profile_name(id))
        {
            parts.push(name.to_owned());
        }
        let destination = config.destination();
        parts.push(destination.label().to_owned());
        match config.provider {
            Provider::ChatGpt if self.chatgpt.plan_enabled => parts.push("ChatGPT plan".into()),
            provider if provider.is_cli() || provider == Provider::ChatGpt => {
                parts.push(provider.to_string());
            }
            _ if destination != Destination::Local => parts.push(destination.describe()),
            _ => {}
        }
        let model = config.model.trim();
        if !model.is_empty() {
            parts.push(model.to_owned());
        }
        parts.join(" · ")
    }

    /// New chat has something to replace: turns, or a chat whose profile was deleted.
    fn can_start_new_chat(&self) -> bool {
        !self.turns.is_empty() || self.config.with_profile(self.chat.profile).is_none()
    }

    /// `id` when that profile still exists, else the default.
    fn usable_profile(&self, id: u32) -> u32 {
        if self.config.profile_name(id).is_some() {
            id
        } else {
            self.config.default_profile()
        }
    }

    /// Replaces the notch's chat with a new, empty one on `profile`. The old chat was saved
    /// with its last reply, so nothing is lost.
    fn start_chat(&mut self, profile: u32) {
        let newest = self
            .chats
            .iter()
            .map(|c| c.id)
            .max()
            .unwrap_or(0)
            .max(self.chat.id);
        let mut id = model::new_chat_id(newest);
        if newest == i64::MAX {
            while self.chat.id == id || self.chats.iter().any(|chat| chat.id == id) {
                id = id.checked_add(1).unwrap_or(1);
            }
        }
        self.chat = Chat {
            id,
            profile,
            ..Chat::default()
        };
        self.opening = None;
        self.turns.clear();
        // Nothing from the last chat plays on in this one.
        self.fx.forget();
        self.recall = None;
        self.replies.clear();
        self.finish_reveal();
        self.editing = false;
        self.attachment = None;
        self.input.clear();
        self.status.clear();
    }

    /// Puts the current chat at the top of the chat list once it has turns.
    fn touch_chat(&mut self) {
        self.chat.updated = model::unix_seconds();
        self.chats.retain(|c| c.id != self.chat.id);
        if !self.turns.is_empty() {
            self.chats.insert(0, self.chat.clone());
        }
    }

    /// Registers both global shortcuts with the platform thread.
    fn apply_shortcuts(&self) {
        if let Some(controller) = &self.controller {
            controller.shortcut(self.config.shortcut.clone());
            controller.ask_shortcut(self.config.ask_shortcut.trim().to_owned());
            controller.dictate_shortcuts(
                self.config.dictation_shortcut.trim().to_owned(),
                self.config.dictate_prompt_shortcut.trim().to_owned(),
            );
        }
    }

    fn forget_connection_test(&mut self) {
        self.connection = None;
        self.testing = None;
    }

    fn refresh_key_status(&mut self) {
        self.key_status = secrets::key_source(&self.draft_config.endpoint);
        self.legacy_key = secrets::has_legacy_key();
    }

    /// Sends `prompt` as a new turn. With `replace_last`, the last turn is dropped first
    /// (Retry, Edit & resend), so it is neither shown twice nor sent back as context.
    fn send_prompt(&mut self, prompt: String, replace_last: bool) -> Task<Message> {
        if self.deleting.contains(&self.chat.id) {
            self.status = "Wait for the chat deletion to finish.".into();
            return Task::none();
        }
        self.recall = None;
        let Some(config) = self.config.with_profile(self.chat.profile) else {
            self.status =
                "This chat's model profile was deleted. Start a new chat to keep going.".into();
            return Task::none();
        };
        if let Err(error) = config.validate() {
            self.status = error;
            self.react(Mood::Oops, 1.2);
            return Task::none();
        }
        let destination = config.destination();
        if !self.turns.is_empty() && self.chat.destination == model::UNKNOWN_DESTINATION {
            self.status = "This chat comes from an older bloop, which didn't record where it was sent, so bloop won't send it anywhere. Start a new chat to keep going.".into();
            return Task::none();
        }
        if !self.turns.is_empty()
            && !self.chat.destination.is_empty()
            && self.chat.destination != destination.key()
        {
            let before = Destination::from_key(&self.chat.destination);
            self.status = format!(
                "This chat's history went to {}, and bloop won't send it to {}. Start a new chat to use this model.",
                before.describe(),
                destination.describe()
            );
            self.react(Mood::Oops, 1.2);
            return Task::none();
        }
        if config.provider == Provider::ChatGpt {
            if self.chatgpt_busy {
                self.status = "Finish connecting to ChatGPT before sending a message.".into();
                return Task::none();
            }
            if !self.chatgpt.plan_enabled {
                self.status = "Connect your ChatGPT plan under Settings → Model.".into();
                return Task::none();
            }
        }
        self.finish_reveal();
        if replace_last {
            self.turns.pop();
            self.replies.truncate(self.turns.len());
        }
        self.editing = false;
        self.attachment = None;
        if self.turns.is_empty() {
            self.chat.destination = destination.key();
        }
        if self.chat.title.is_empty() {
            self.chat.title = model::title_for(&prompt);
        }
        let messages = model::context(
            &self.turns,
            &prompt,
            &config.instructions,
            config.context.max_turns(),
        );
        self.turns.push(Turn {
            user: prompt,
            assistant: String::new(),
            complete: false,
        });
        if self.turns.len() > MAX_TURNS {
            self.turns.remove(0);
            if !self.replies.is_empty() {
                self.replies.remove(0);
            }
        }
        self.reveal = (!self.reduce_motion()).then_some(0);
        self.sync_replies();
        let typed = std::mem::take(&mut self.input);
        if !self.reduce_motion() {
            self.fx.sent(self.chat.id, self.turns.len() - 1, typed);
        }
        self.status.clear();
        self.opening = None;
        self.touch_chat();
        self.request_id += 1;
        let id = self.request_id;
        let stream = iced::stream::channel(16, async move |mut output| {
            let result = provider::chat(&config, &messages, |event| {
                let mut sender = output.clone();
                async move { sender.send(Message::Chunk(id, event)).await.is_ok() }
            })
            .await
            .map_err(|e| e.to_string());
            let _ = output.send(Message::Finished(id, result)).await;
        });
        let (task, handle) = Task::run(stream, |message| message).abortable();
        self.request = Some(handle);
        let busy = self.present(Event::Busy(true));
        Task::batch([task, self.scroll_to_end(), busy])
    }

    fn chatgpt_can_manage(&self) -> bool {
        !self.loading && !self.chatgpt_busy && self.request.is_none()
    }

    fn apply_choice(&mut self, choice: &Choice) {
        if choice.provider != self.draft_config.provider
            || choice.endpoint != self.draft_config.endpoint
        {
            // A pasted key belongs to the server it was pasted for.
            self.key_draft.clear();
            self.forget_connection_test();
        }
        // Re-picking the CLI already in use keeps the model the user typed for it.
        if !(choice.provider.is_cli() && choice.provider == self.draft_config.provider) {
            self.draft_config.model = choice.model.clone();
        }
        self.draft_config.provider = choice.provider;
        self.draft_config.endpoint = choice.endpoint.clone();
        self.refresh_key_status();
    }

    /// API key field for providers that take one, or where the key comes from.
    fn key_field(&self) -> Option<Element<'_, Message>> {
        if !matches!(
            self.draft_config.provider,
            Provider::OpenAi | Provider::Unsloth
        ) {
            return None;
        }
        let t = self.tokens();
        let note = |copy: &'static str| text(copy).size(12).color(t.muted_foreground);
        let control: Element<'_, Message> = match self.key_status {
            KeySource::Environment => note("Using BLOOP_API_KEY from the environment").into(),
            status => {
                let input = self
                    .input(
                        if status == KeySource::Saved {
                            "Paste a new key to replace it"
                        } else {
                            "Paste the key (sk-…)"
                        },
                        &self.key_draft,
                        Message::ApiKey,
                    )
                    .secure(true);
                let mut column = column![
                    row![
                        input,
                        self.small_button(
                            Icon::ClipboardPaste,
                            "Paste key",
                            "Paste key",
                            Message::PasteKey,
                        ),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                ]
                .spacing(6);
                if status == KeySource::None && self.legacy_key {
                    column = column.push(
                        row![
                            note("An older bloop saved a key without a server. Use it here?")
                                .width(Length::Fill),
                            self.button("Use it for this server", Variant::Ghost)
                                .on_press(Message::BindLegacyKey),
                        ]
                        .align_y(Alignment::Center),
                    );
                }
                if status == KeySource::Saved {
                    column = column.push(
                        row![
                            note("Saved in Windows Credential Manager"),
                            Space::new().width(Length::Fill),
                            self.icon_action(
                                Icon::Trash,
                                "Remove key",
                                "Remove the saved key",
                                Variant::Ghost,
                                Some(Message::RemoveKey),
                            ),
                        ]
                        .align_y(Alignment::Center),
                    );
                }
                column.into()
            }
        };
        Some(field("API key", control))
    }

    fn cancel(&mut self) -> Task<Message> {
        if let Some(handle) = self.request.take() {
            handle.abort();
            if let Some(turn) = self.turns.last_mut() {
                turn.assistant.shrink_to_fit();
            }
        }
        self.request_id += 1;
        self.finish_reveal();
        self.present(Event::Cancelled)
    }

    fn persist(&mut self) -> Task<Message> {
        if self.loading || self.storage_disabled {
            return Task::none();
        }
        if self.db_path.is_none() {
            return Task::none();
        }
        let chat = (!self.turns.is_empty() && !self.deleting.contains(&self.chat.id))
            .then(|| (self.chat.clone(), self.turns.clone()));
        self.queue(jobs::Job::Save {
            config: Box::new(self.config.clone()),
            chat,
        })
    }

    fn present(&mut self, event: Event) -> Task<Message> {
        self.present_at(event, Instant::now())
    }

    /// Feeds `event` to the presence state machine and turns its result into
    /// window work: size animation, hide/show, and focus.
    fn present_at(&mut self, event: Event, now: Instant) -> Task<Message> {
        let (state_before, shape_before) = (self.presence.state(), self.presence.shape());
        let swell_before = self.swell();
        let target = if event == Event::Shortcut {
            platform::Target::Active
        } else {
            platform::Target::Current
        };
        // The pill's click opens the slides; the shortcut, "Hey bloop" and the rest the chat.
        let panel = match (&event, state_before) {
            (Event::Click, State::Hover) => self.panel_for_click(true),
            (Event::Click, _) => self.panel_for_click(false),
            _ => slides::Panel::Chat,
        };
        self.presence.on(event, now);
        let (state, shape) = (self.presence.state(), self.presence.shape());
        if state == State::Open && state_before != State::Open {
            self.slides.panel = panel;
        }
        if state_before == State::Open && state != State::Open {
            // The slider goes with the panel, so its release would never come.
            self.music.seeking = None;
        }
        // Peek and Hover share the pill's shape, but only the pill under the pointer swells,
        // and it settles back as soon as the pointer leaves.
        let swell_changed = self.swell() != swell_before;
        let mut tasks = Vec::new();
        if state == State::Open && state_before != State::Open {
            // The Now slide's weather, if it is stale.
            tasks.push(self.refresh_weather());
        }
        if state == State::Hover && state_before != State::Hover {
            self.react(Mood::Perk, 0.6);
        }
        if state == State::Open && state_before != State::Open {
            // "Follow Windows" picks up a theme switch the next time the panel opens.
            self.system_light = platform::light_theme_system();
            if let Some(controller) = &self.controller {
                controller.media(platform::MediaControl::Refresh);
            }
        }
        if shape != shape_before || swell_changed {
            if shape != shape_before && shape_before == Shape::Sliver {
                // Coming out of the sliver: pick up resolution, scaling or taskbar changes.
                tasks.push(self.place_window(target));
            }
            self.retarget(shape, now);
            if self.reduce_motion() {
                tasks.push(self.update_region());
            }
        }
        if let Some(id) = self.window {
            let hidden = state == State::Hidden;
            if hidden != (state_before == State::Hidden) {
                tasks.push(window::set_mode(
                    id,
                    if hidden {
                        window::Mode::Hidden
                    } else {
                        window::Mode::Windowed
                    },
                ));
            }
            if state == State::Open && state_before != State::Open {
                tasks.push(window::gain_focus(id));
                tasks.push(widget::operation::focus("prompt"));
            }
        }
        let was_away = matches!(state_before, State::Open | State::Hidden);
        if was_away && !matches!(state, State::Open | State::Hidden) {
            // The panel closed or the notch came back: a waiting "update ready" can show now.
            tasks.push(self.peek_update_if_pending());
        }
        Task::batch(tasks)
    }

    /// Drawn notch size right now.
    pub fn size(&self) -> Size {
        let (w, h) = self.spring.size();
        // An overshoot never reaches past the window.
        let canvas = self.canvas_size();
        Size::new(w.min(canvas.width), h.min(canvas.height))
    }

    /// Notch size for each presence shape, from the notch width setting.
    pub fn size_for(&self, shape: Shape) -> Size {
        let (w, h) = match shape {
            Shape::Sliver => NotchWidth::SLIVER,
            Shape::Compact => self.config.notch_width.compact(),
            Shape::Expanded if self.slides.panel == slides::Panel::Slides => {
                let (w, _) = self.config.notch_width.compact();
                (
                    w + slides::EXTRA_WIDTH,
                    panel_height(slides::HEIGHT, self.work_height),
                )
            }
            Shape::Expanded => {
                let (w, h) = self.config.notch_width.panel();
                (w, panel_height(h, self.work_height))
            }
        };
        Size::new(w, h)
    }

    /// Where the spring takes the notch for `shape`: [`Self::size_for`], swollen a little
    /// while the pointer rests on the pill.
    fn target_size(&self, shape: Shape) -> Size {
        let size = self.size_for(shape);
        let (w, h) = self.swell();
        Size::new(size.width + 2.0 * w, size.height + h)
    }

    /// How far the hovered pill grows on each side and downward, or nothing.
    fn swell(&self) -> (f32, f32) {
        if self.presence.state() == State::Hover && self.presence.inside() {
            (HOVER_SWELL.width / 2.0, HOVER_SWELL.height)
        } else {
            (0.0, 0.0)
        }
    }

    /// Extra left, right and bottom padding for the pill's content while it swells, so the
    /// words stay put: the pill grows on both sides when centred and only inward at an
    /// edge.
    fn swell_padding(&self) -> (f32, f32, f32) {
        let (side, below) = self.swell();
        let (left, right) = match self.config.notch_position {
            NotchPosition::Centre => (side, side),
            NotchPosition::Left => (0.0, 2.0 * side),
            NotchPosition::Right => (2.0 * side, 0.0),
        };
        (left, right, below)
    }

    /// The fixed window: big enough for the open panel.
    pub fn canvas_size(&self) -> Size {
        // Always the widest panel: width changes then never resize the window, so the notch
        // stays inside it while it animates to the new width.
        let (w, h) = full_canvas();
        Size::new(w, canvas_height(h, self.work_height))
    }

    /// Where a rect of `size` sits horizontally in the canvas for the notch position.
    fn x_in_canvas(&self, width: f32) -> f32 {
        let canvas = self.canvas_size().width;
        match self.config.notch_position {
            NotchPosition::Centre => (canvas - width) / 2.0,
            NotchPosition::Left => 0.0,
            NotchPosition::Right => canvas - width,
        }
    }

    /// Where the content is laid out: at the shape's final size, not the animated one, so
    /// text and controls never re-flow while the notch grows. The window region (cut to
    /// the drawn outline) hides whatever is outside the notch.
    pub fn content_rect(&self) -> iced::Rectangle {
        let size = self.target_size(self.presence.shape());
        iced::Rectangle::new(iced::Point::new(self.x_in_canvas(size.width), 0.0), size)
    }

    /// Where the notch is drawn inside the fixed window: top-aligned, placed per position.
    pub fn notch_rect(&self) -> iced::Rectangle {
        let size = self.size();
        iced::Rectangle::new(iced::Point::new(self.x_in_canvas(size.width), 0.0), size)
    }

    pub fn animating(&self) -> bool {
        !self.spring.settled()
    }

    /// Something drawn needs redraw-synced frames: the notch itself, the slides' tabs or
    /// the Music controls' springs, a theme crossfade or the chat's micro-animations.
    fn moving(&self) -> bool {
        self.animating()
            || self.slides.moving()
            || self.music.moving()
            || self.theme_moving()
            || self.fx.moving()
    }

    fn reduce_motion(&self) -> bool {
        match self.config.reduce_motion {
            ReduceMotion::System => self.system_reduce,
            ReduceMotion::On => true,
            ReduceMotion::Off => false,
        }
    }

    /// Sizes and places the fixed window, then cuts its click-through region.
    /// Applies an appearance change to the saved and the draft config and saves it now.
    fn updates_dir(&self) -> Option<PathBuf> {
        Some(self.db_path.as_ref()?.parent()?.join("updates"))
    }

    /// What the pill says: a peek's message, else "Update X ready" when nothing more
    /// important (a warning) is pending, else the mascot's status.
    pub fn pill_status(&self) -> String {
        if let Some(message) = self.presence.message() {
            return message.to_owned();
        }
        let quiet = self.status.is_empty()
            && self.storage_warning.is_empty()
            && self.desktop_warning.is_empty();
        match &self.update_state {
            UpdateState::Ready(version, _) if quiet => format!("Update {version} ready"),
            _ if quiet && matches!(self.mood(), Mood::Idle | Mood::Perk) => self
                .playing_line()
                .unwrap_or_else(|| self.status_line().to_owned()),
            _ => self.status_line().to_owned(),
        }
    }

    fn ready_text(&self) -> Option<String> {
        match &self.update_state {
            UpdateState::Ready(version, _) => {
                Some(format!("Update {version} ready — click to restart"))
            }
            _ => None,
        }
    }

    /// One line for the dashboard's update status.
    pub fn update_status(&self) -> String {
        match &self.update_state {
            UpdateState::Idle if self.release_page.is_some() => self
                .release_page
                .map(|version| format!("{version} available"))
                .unwrap_or_default(),
            UpdateState::Idle if self.up_to_date => "Up to date".into(),
            UpdateState::Idle => String::new(),
            UpdateState::Checking => "Checking…".into(),
            UpdateState::Downloading(version, percent) => {
                format!("Downloading {version} ({percent} %)")
            }
            UpdateState::Ready(version, _) => format!("{version} ready"),
            UpdateState::Failed(error) => error.clone(),
        }
    }

    /// After a failed check or download: the next scheduled check comes 5 min later, then
    /// 10, 20, … up to the usual six hours, instead of a full six hours after a blip.
    fn retry_update_later(&mut self, now: Instant) {
        let factor = 2u32.saturating_pow(self.update_failures.min(16));
        let delay = UPDATE_RETRY.saturating_mul(factor).min(UPDATE_EVERY);
        self.update_failures = self.update_failures.saturating_add(1);
        self.next_check = self.next_check.min(now + delay);
    }

    fn start_download(&mut self, release: Release) -> Task<Message> {
        let Some(dir) = self.updates_dir() else {
            self.update_state =
                UpdateState::Failed("Couldn't download the update: no data folder.".into());
            return Task::none();
        };
        let version = release.version;
        self.update_state = UpdateState::Downloading(version, 0);
        Task::run(
            iced::stream::channel(8, async move |mut output| {
                let mut progress = output.clone();
                let result = update::download(&release, &dir, |percent| {
                    let _ = progress.try_send(Message::UpdateProgress(version, percent));
                })
                .await
                .map(|path| (version, path))
                .map_err(|e| e.to_string());
                let _ = output.send(Message::UpdateReady(result)).await;
            }),
            |message| message,
        )
    }

    /// Shows "Update X ready" now, or after the reply that is streaming.
    fn peek_update_if_pending(&mut self) -> Task<Message> {
        let visible = !matches!(self.presence.state(), State::Open | State::Hidden);
        if !self.update_peek_pending || self.request.is_some() || !visible {
            return Task::none();
        }
        self.update_peek_pending = false;
        match self.ready_text() {
            Some(text) => self.notify(live::Notice::Update, text),
            None => Task::none(),
        }
    }

    /// Saves, starts the installer (which reopens bloop) and quits; stays open on failure.
    fn install_update(&mut self) -> Task<Message> {
        let UpdateState::Ready(_, path) = &self.update_state else {
            return Task::none();
        };
        if self.request.is_some() {
            return Task::none();
        }
        if !self.idle_storage() {
            // Finish the queued writes first; `jobs` comes back here when they're done.
            self.install_after_save = true;
            return Task::none();
        }
        if !self.failed_saves.is_empty() {
            self.install_after_save = true;
            return self.persist();
        }
        let path = path.clone();
        if let (Some(db), false) = (&self.db_path, self.storage_disabled)
            && let Err(error) = storage::save(db, &self.config, Some((&self.chat, &self.turns)))
        {
            self.update_state =
                UpdateState::Failed(format!("Couldn't save before updating: {error}"));
            return Task::none();
        }
        match (self.installer_launcher)(&path) {
            Ok(()) => {
                self.quitting = true;
                iced::exit()
            }
            Err(error) => {
                self.update_state =
                    UpdateState::Failed(format!("Couldn't start the update: {error}"));
                Task::none()
            }
        }
    }

    fn apply_live(&mut self, change: impl Fn(&mut Config)) -> Task<Message> {
        change(&mut self.config);
        change(&mut self.draft_config);
        self.persist()
    }

    /// After a notch size or position change: retarget the notch and re-place the window.
    fn relayout(&mut self, animate: bool) -> Task<Message> {
        self.retarget(self.presence.shape(), Instant::now());
        if !animate {
            self.spring.snap();
        }
        self.place_window(platform::Target::Current)
    }

    /// Points the spring at `shape`. Starting from rest, the clock starts now, so the first
    /// frame advances by its real interval instead of a guessed 1/60 s.
    fn retarget(&mut self, shape: Shape, now: Instant) {
        if !self.animating() {
            self.last_frame = Some(now);
        }
        let target = self.target_size(shape);
        let (w, h) = self.spring.size();
        self.growing = target.width * target.height > w * h;
        self.spring.set_target(target.width, target.height);
        if self.reduce_motion() {
            self.spring.snap();
        }
    }

    fn place_window(&mut self, target: platform::Target) -> Task<Message> {
        self.placements = self.placements.wrapping_add(1);
        let Some(id) = self.window else {
            return Task::none();
        };
        // The full-height canvas: the platform cuts it to the work area of whichever monitor
        // the notch lands on and reports that height back, so the window and `canvas_size`
        // agree after a move between monitors of different height or scale.
        let (w, h) = full_canvas();
        let canvas = Size::new(w, h);
        let position = self.config.notch_position;
        self.region = None;
        let placement = self.placements;
        Task::batch([
            window::run(id, move |w| platform::place_on(w, canvas, position, target))
                .map(move |height| Message::WorkArea(placement, height)),
            self.update_region(),
        ])
    }

    /// Re-cuts the window region to the drawn outline when it moved by a whole pixel, so
    /// clicks outside the visible notch reach the windows below.
    fn update_region(&mut self) -> Task<Message> {
        let Some(id) = self.window else {
            return Task::none();
        };
        let rect = self.notch_rect();
        let key = (
            rect.width.round() as i32,
            rect.height.round() as i32,
            rect.x.round() as i32,
        );
        if self.region == Some(key) {
            return Task::none();
        }
        self.region = Some(key);
        self.region_cuts = self.region_cuts.wrapping_add(1);
        let outline: Vec<(f32, f32)> =
            mascot::notch_outline(rect.size(), self.shoulder(), self.corner_radius())
                .into_iter()
                .map(|(x, y)| (x + rect.x, y))
                .collect();
        window::run(id, move |window| platform::shape(window, &outline)).discard()
    }

    /// With `BLOOP_FRAME_LOG=<file>`, appends one line per animation: frame count, the
    /// longest interval and how many frames took over 2.5 × the median.
    fn write_frame_log(&mut self) {
        let Some(path) = std::env::var_os("BLOOP_FRAME_LOG") else {
            return;
        };
        let mut dts = std::mem::take(&mut self.frame_log);
        if dts.len() < 2 {
            return;
        }
        dts.remove(0); // the first frame has no real interval
        let mut sorted = dts.clone();
        sorted.sort_by(f32::total_cmp);
        let median = sorted[sorted.len() / 2];
        let longest = sorted[sorted.len() - 1];
        let slow = dts.iter().filter(|dt| **dt > median * 2.5).count();
        let line = format!(
            "frames={} median_ms={:.2} longest_ms={:.2} slow={}\n",
            dts.len() + 1,
            median * 1000.0,
            longest * 1000.0,
            slow
        );
        use std::io::Write;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = file.write_all(line.as_bytes());
        }
    }

    /// Grows from the pill's round ends to the island's generous open corners.
    fn corner_radius(&self) -> f32 {
        let height = self.size().height;
        (15.0 + (height - 40.0).clamp(0.0, 120.0) * 0.18).min(height / 2.0)
    }

    /// Shoulders shrink with the notch so the 5 px sliver keeps its silhouette.
    fn shoulder(&self) -> f32 {
        let height = self.size().height;
        let expansion = ((height - 40.0) / 80.0).clamp(0.0, 1.0);
        let max = COMPACT_SHOULDER + (SHOULDER - COMPACT_SHOULDER) * expansion;
        (height * 0.6).clamp(3.0, max)
    }

    /// Keeps to the newest text, unless the user scrolled up to read something earlier.
    fn scroll(&self) -> Task<Message> {
        if self.follow.stick {
            widget::operation::snap_to("conversation", scrollable::RelativeOffset::END)
        } else {
            Task::none()
        }
    }

    /// Jumps to the newest text and follows it again (a new prompt, another chat).
    fn scroll_to_end(&mut self) -> Task<Message> {
        self.follow = Follow::default();
        self.scroll()
    }

    fn button<'a>(&self, label: &'a str, variant: Variant) -> glow::Pressable<'a, Message> {
        self.pressable(
            button(text(label).size(13).font(MEDIUM)).padding([7, 12]),
            variant,
            style::RADIUS,
        )
    }

    /// `button` in the resting look of `variant`, with the animated hover and press of its
    /// tint (see [`glow`]).
    fn pressable<'a>(
        &self,
        button: button::Button<'a, Message>,
        variant: Variant,
        radius: f32,
    ) -> glow::Pressable<'a, Message> {
        let t = self.tokens();
        glow::Pressable::new(
            button.style(style::btn_calm(t, variant, radius)),
            radius,
            glow::Tint::for_variant(t, variant),
            !self.reduce_motion(),
        )
    }

    /// A ghost button showing `icon` with a tooltip, or `word` until the icon font loads.
    fn icon_button<'a>(
        &self,
        icon: Icon,
        word: &'a str,
        tip: &'a str,
        message: Message,
    ) -> Element<'a, Message> {
        self.icon_action(icon, word, tip, Variant::Ghost, Some(message))
    }

    /// A button showing `icon` with `tip` on hover, or `word` until the icon font loads.
    /// `None` shows it disabled.
    fn icon_action<'a>(
        &self,
        icon: Icon,
        word: &'a str,
        tip: &'a str,
        variant: Variant,
        message: Option<Message>,
    ) -> Element<'a, Message> {
        self.icon_action_scaled(icon, word, tip, variant, message, None)
    }

    /// [`Island::icon_action`] with the glyph drawn at `scale` inside a fixed box.
    fn icon_action_scaled<'a>(
        &self,
        icon: Icon,
        word: &'a str,
        tip: &'a str,
        variant: Variant,
        message: Option<Message>,
        scale: Option<f32>,
    ) -> Element<'a, Message> {
        let (label, padding): (Element<'a, Message>, [u16; 2]) = if self.icons_ready {
            (icon_glyph(icon, 16.0, scale), [7, 9])
        } else {
            (text(word).size(13).font(MEDIUM).into(), [7, 12])
        };
        // Filled actions (send, stop) are round; ghost ones keep the toolbar's corners.
        let radius = if matches!(variant, Variant::Ghost) {
            style::RADIUS
        } else {
            999.0
        };
        let button = self
            .pressable(button(label).padding(padding), variant, radius)
            .on_press_maybe(message);
        self.tip(button, tip)
    }

    /// An on/off switch whose knob slides (see [`switch`]).
    fn switch<'a>(&self, on: bool) -> switch::Switch<'a, Message> {
        switch::switch(on, !self.reduce_motion())
    }

    /// `content` with an animated hover highlight and press dip (see [`glow`]).
    fn glow<'a>(
        &self,
        content: impl Into<Element<'a, Message>>,
        radius: f32,
    ) -> Element<'a, Message> {
        // Dark over the light theme, light over the dark one, blended while it fades.
        let tint = glow::Tint {
            color: style::blend(iced::Color::WHITE, iced::Color::BLACK, self.theme_blend()),
            strength: 1.0,
        };
        glow::glow(content, radius, tint, !self.reduce_motion())
    }

    /// `content` with `tip` shown below it after a moment's hover.
    fn tip<'a>(
        &self,
        content: impl Into<Element<'a, Message>>,
        tip: &'a str,
    ) -> Element<'a, Message> {
        let t = self.tokens();
        tip::tip(
            content,
            tip,
            tip::Card {
                background: t.background,
                border: t.border,
                radius: style::CARD_RADIUS,
            },
            TOOLTIP_DELAY,
            TOOLTIP_GAP,
            !self.reduce_motion(),
        )
    }

    fn input<'a>(
        &self,
        placeholder: &'a str,
        value: &'a str,
        on_input: fn(String) -> Message,
    ) -> focus::RingInput<'a, Message> {
        let t = self.tokens();
        focus::RingInput::new(
            text_input(placeholder, value)
                .on_input(on_input)
                .padding([8, 12])
                .size(14)
                .style(style::input_calm(t)),
            t.ring,
            style::RADIUS,
            !self.reduce_motion(),
        )
    }

    fn status_line(&self) -> &'static str {
        match self.mood() {
            Mood::Thinking => "Thinking…",
            Mood::Talking => "Replying…",
            Mood::Happy => "All done",
            Mood::Laughing => "Haha",
            Mood::Mad => "Hmph",
            Mood::Oops => "Oops",
            Mood::Sleepy => "Napping",
            Mood::Typing => "Listening…",
            Mood::Idle | Mood::Perk => "Ask anything",
        }
    }

    pub fn view(&self, id: window::Id) -> Element<'_, Message> {
        if self.app_window == Some(id) {
            return self.app_view();
        }
        if self.dictation.bubble == Some(id) {
            return self.overlay_view();
        }
        if self.talk.window == Some(id) {
            return self.talk_view();
        }
        self.notch_view()
    }

    /// The notch's own fill: black like the bezel in dark mode, blended with the theme.
    fn notch_fill(&self) -> iced::Color {
        style::blend(
            iced::Color::from_rgb8(0, 0, 0),
            Tokens::new(true).background,
            self.theme_blend(),
        )
    }

    fn notch_view(&self) -> Element<'_, Message> {
        let t = self.tokens();
        let shape = self.presence.shape();
        let target = self.size_for(shape);
        let rect = self.notch_rect();
        let content: Element<'_, Message> = match shape {
            Shape::Sliver => Space::new().into(),
            Shape::Expanded if self.slides.panel == slides::Panel::Slides => self.slides_content(),
            Shape::Expanded => self.panel_content(),
            Shape::Compact => self.pill_content(),
        };
        // The expanded layout stays fixed and fades in as both axes make room for it.
        // Compact controls can reappear while the larger shell is still folding away.
        let shown = notch_reveal(shape, rect.size(), target);
        let background = self.notch_fill();
        let notch = |fill: iced::Color, outline: Option<iced::Color>| {
            canvas(Notch {
                fill,
                outline,
                shoulder: self.shoulder(),
                radius: self.corner_radius(),
            })
            .width(rect.width)
            .height(rect.height)
        };
        let target_rect = self.content_rect();
        let content = container(content)
            .width(target_rect.width)
            .height(target_rect.height)
            .padding(Padding {
                top: 12.0 * (1.0 - shown),
                ..Padding::ZERO
            });
        // Layers over the whole fixed canvas: the notch fill, the content at its final size,
        // then a veil in the notch's own shape that fades the content in, with the light
        // theme's outline drawn last so it stays crisp.
        // The light theme's outline fades in and out with the theme.
        let blend = self.theme_blend();
        let outline = (blend > 0.0).then_some(iced::Color {
            a: t.border.a * blend,
            ..t.border
        });
        let veil = iced::Color {
            a: 1.0 - shown,
            ..background
        };
        stack![
            Space::new().width(Length::Fill).height(Length::Fill),
            place(rect, notch(background, None).into()),
            place(target_rect, content.into()),
            place(rect, notch(veil, outline).into()),
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    /// The open panel: header, separator and chat or setup.
    fn panel_content(&self) -> Element<'_, Message> {
        let t = self.tokens();
        let status = self.presence.message().unwrap_or(self.status_line());
        let poke = self
            .pressable(button(self.mascot(36.0)).padding(0), Variant::Bare, 0.0)
            .on_press(Message::PokeMascot);
        let header = row![
            poke,
            column![
                text("bloop").size(15).font(MEDIUM),
                text(status).size(12).color(t.muted_foreground),
            ],
            Space::new().width(Length::Fill),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let (theme_icon, theme_word, theme_tip) = if self.light() {
            (Icon::Moon, "Dark", "Dark mode")
        } else {
            (Icon::Sun, "Light", "Light mode")
        };
        let header = header
            .push(self.icon_action_scaled(
                theme_icon,
                theme_word,
                theme_tip,
                Variant::Ghost,
                Some(Message::Theme),
                Some(self.theme_pop()),
            ))
            .push(self.icon_button(
                Icon::SlidersHorizontal,
                "Settings",
                "Settings",
                Message::OpenWindow,
            ))
            .push(self.icon_button(
                Icon::PanelTop,
                "Home",
                "Time, music and controls",
                Message::Slides(slides::Action::OpenSlides),
            ))
            .push(self.icon_button(Icon::ChevronUp, "Hide", "Hide", Message::Toggle));
        let mut panel = column![header].spacing(14);
        if let Some(media) = self.media_row() {
            panel = panel.push(media);
        }
        panel
            .push(self.chat_view())
            .padding(Padding {
                top: 10.0,
                bottom: 18.0,
                left: SHOULDER + 18.0,
                right: SHOULDER + 18.0,
            })
            .into()
    }

    /// The pill shown on hover and for peeks. A peek's message takes the wordmark's place,
    /// so it has the room; anything still too long ends in "…" on one line instead of
    /// wrapping past the pill's bottom.
    fn pill_content(&self) -> Element<'_, Message> {
        let t = self.tokens();
        // The hovered pill is laid out at its swollen size so all of it takes the click;
        // the extra padding keeps the words where they were.
        let (left, right, below) = self.swell_padding();
        if let Some(live) = self.live_pill() {
            return button(live)
                .on_press(Message::OpenClick)
                .style(style::btn(t, Variant::Bare))
                .padding(Padding {
                    top: 3.0,
                    bottom: 7.0 + below,
                    left: COMPACT_SHOULDER + 10.0 + left,
                    right: COMPACT_SHOULDER + 16.0 + right,
                })
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        }
        let status = self.pill_status();
        let wordmark = self.presence.message().is_none();
        let chars = pill_chars(self.size_for(Shape::Compact).width, wordmark);
        let status = container(
            text(fit_line(&status, chars).into_owned())
                .size(PILL_TEXT)
                .color(t.muted_foreground)
                .wrapping(text::Wrapping::None),
        )
        .width(Length::Fill)
        .align_x(if wordmark {
            iced::alignment::Horizontal::Right
        } else {
            iced::alignment::Horizontal::Left
        })
        .clip(true);
        let mut header = row![self.mascot(26.0)]
            .spacing(8)
            .align_y(Alignment::Center);
        if wordmark {
            header = header.push(text("bloop").size(14).font(MEDIUM));
        }
        let header = header.push(status);
        button(header)
            .on_press(Message::OpenClick)
            .style(style::btn(t, Variant::Bare))
            .padding(Padding {
                top: 5.0,
                bottom: 9.0 + below,
                left: COMPACT_SHOULDER + 10.0 + left,
                right: COMPACT_SHOULDER + 18.0 + right,
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    /// Keeps one parsed reply per turn. A reply whose text grew since it was last parsed
    /// is extended rather than parsed again, so streaming only parses the new text.
    fn sync_replies(&mut self) {
        self.replies.truncate(self.turns.len());
        for index in 0..self.turns.len() {
            let shown = shown(&self.turns, self.reveal, index);
            match self.replies.get_mut(index) {
                Some(reply) => reply.update(shown),
                None => self.replies.push(rich::Reply::new(shown)),
            }
        }
    }

    /// The part of a reply on screen: all of it, except while the newest one types out.
    fn shown(&self, index: usize) -> &str {
        shown(&self.turns, self.reveal, index)
    }

    fn shown_last(&self) -> &str {
        self.shown(self.turns.len().saturating_sub(1))
    }

    /// Types out a few more characters of the newest reply: at least three per tick
    /// (about 90 a second), more when text piles up, so it never lags far behind. Once the
    /// reply is complete and fully shown, Bloop has its reaction.
    fn advance_reveal(&mut self) {
        if let Some(end) = self.reveal {
            let text = self.turns.last().map_or("", |t| t.assistant.as_str());
            let rest = text.get(end..).unwrap_or_default();
            let step = (rest.chars().count() / 6).max(3);
            let added = rest.char_indices().nth(step).map_or(rest.len(), |(i, _)| i);
            let end = end + added;
            if end < text.len() || self.request.is_some() {
                self.reveal = Some(end);
                self.sync_replies();
                return;
            }
            self.reveal = None;
            self.sync_replies();
        }
        if self.request.is_none()
            && let Some(mood) = self.after_reveal.take()
        {
            let seconds = if mood == Mood::Laughing { 2.4 } else { 1.6 };
            self.react(mood, seconds);
        }
    }

    /// Shakes the newest reply (it failed or was stopped).
    fn shake_last(&mut self) {
        if !self.reduce_motion() && !self.turns.is_empty() {
            self.fx.shake(self.chat.id, self.turns.len() - 1);
        }
    }

    /// Shows the newest reply in full at once and drops any pending reaction.
    fn finish_reveal(&mut self) {
        self.reveal = None;
        self.after_reveal = None;
        self.sync_replies();
    }

    fn chat_view(&self) -> Element<'_, Message> {
        let t = self.tokens();
        let mut history = column![].spacing(16).width(Length::Fill);
        if self.turns.is_empty() {
            let suggestion = |label: &'static str, prompt: &'static str| {
                button(
                    row![
                        text(label).size(14),
                        Space::new().width(Length::Fill),
                        text("→").size(14).color(t.muted_foreground),
                    ]
                    .align_y(Alignment::Center),
                )
                .padding([10, 14])
                .width(Length::Fill)
                .on_press(Message::Suggest(prompt))
                .style(style::btn(t, Variant::Outline))
            };
            let greeter = button(self.mascot(72.0))
                .padding(0)
                .style(style::btn(t, Variant::Bare))
                .on_press(Message::PokeMascot);
            history = history
                .push(Space::new().height(8))
                .push(greeter)
                .push(text("How can I help?").size(26).font(MEDIUM))
                .push(
                    text("Ask anything. bloop talks to the model you choose, right here in your notch.")
                        .size(14)
                        .color(t.muted_foreground),
                )
                .push(Space::new().height(6))
                .push(suggestion(
                    "Help me untangle an idea",
                    "Help me untangle an idea. Ask me one useful question to get started.",
                ))
                .push(suggestion(
                    "Make something worth writing",
                    "Help me write something. Ask me what I want to say and who it is for.",
                ));
        }
        let last = self.turns.len().saturating_sub(1);
        let fill = self.notch_fill();
        let chat = self.chat.id;
        for (index, turn) in self.turns.iter().enumerate() {
            // A new bubble rises from the composer into the gap below it.
            let bubble = appear(
                container(prose(&turn.user).size(14))
                    .padding([8, 12])
                    .max_width(380)
                    .style(style::bubble(t)),
            )
            .look(self.fx.bubble_look(chat, index))
            .anchor(1.0, 1.0)
            .veil(fill, 18.0)
            .clip(chat_motion::BUBBLE_RISE);
            let mut label = row![].spacing(8).align_y(Alignment::Center);
            let (mood, since) = self.reply_mood(index);
            if self.config.mascot {
                let blink = index == last && self.blink_until.is_some_and(|u| self.now < u);
                label = label.push(self.draw_mascot(mood, since, blink, 22.0));
            }
            label = label.push(
                text("bloop")
                    .size(12)
                    .font(MEDIUM)
                    .color(t.muted_foreground),
            );
            let doing = match mood {
                Mood::Thinking => "is thinking…",
                Mood::Talking => "is typing…",
                Mood::Laughing if index == last => "is cracking up",
                Mood::Mad if index == last => "is grumpy",
                _ => "",
            };
            if !doing.is_empty() {
                label = label.push(text(doing).size(12).color(t.muted_foreground));
            }
            let streaming = index == last && self.request.is_some();
            if !turn.complete && !streaming {
                label = label.push(
                    container(text("Interrupted").size(11))
                        .padding([1, 8])
                        .style(style::badge(t)),
                );
            }
            let shown = self.shown(index);
            let reply: Option<Element<'_, Message>> = match self.replies.get(index) {
                // Waiting for the first word: typing dots beside Bloop's thinking face.
                _ if shown.is_empty() && streaming => Some(self.typing_dots()),
                _ if shown.is_empty() => None,
                Some(reply) => Some(reply.view(t, self.copied.as_deref(), self.icons_ready)),
                None => Some(text(shown).size(14).into()),
            };
            // The reply fades up as it starts; the typewriter grows it from there.
            let reply = reply.map(|reply| {
                Element::from(
                    appear(reply)
                        .look(self.fx.reply_look(chat, index))
                        .anchor(0.0, 0.0)
                        .veil(fill, 0.0)
                        .clip(chat_motion::REPLY_RISE),
                )
            });
            let mut entry = column![label].spacing(4);
            if let Some(reply) = reply {
                entry = entry.push(reply);
            }
            if let Some(actions) = self.reply_actions(index, turn) {
                entry = entry.push(actions);
            }
            // A failed or stopped reply shakes its head.
            let entry = appear(entry).look(self.fx.shake_look(chat, index));
            history = history
                .push(row![Space::new().width(Length::Fill), bubble])
                .push(entry);
        }
        let mut body = column![
            scrollable(history)
                .id("conversation")
                .on_scroll(Message::Scrolled)
                .height(Length::Fill)
                .direction(scrollable::Direction::Vertical(
                    scrollable::Scrollbar::new()
                        .width(4)
                        .scroller_width(4)
                        .spacing(6),
                ))
                .style(style::scroll(t))
        ]
        .spacing(10);
        for warning in [&self.storage_warning, &self.desktop_warning, &self.status] {
            if !warning.is_empty() {
                body = body.push(
                    container(prose(warning).size(13).color(t.destructive))
                        .padding([8, 12])
                        .width(Length::Fill)
                        .style(style::card(t, t.background)),
                );
            }
        }
        if let Some(card) = self.attachment_card() {
            body = body.push(card);
        }
        if self.editing {
            body = body.push(
                row![
                    text("Editing your last message. Sending replaces it and its reply.")
                        .size(12)
                        .color(t.muted_foreground),
                    Space::new().width(Length::Fill),
                    self.small_button(Icon::X, "Cancel", "Stop editing", Message::CancelEdit),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        let ghost = self.fx.ghost();
        // The placeholder waits until the sent text has lifted away.
        let placeholder = if ghost.is_some() {
            ""
        } else {
            "What's on your mind?"
        };
        let input = text_input(placeholder, &self.input)
            .id("prompt")
            .padding([8, 6])
            .size(14)
            .on_input(Message::Input)
            .on_submit(Message::Send)
            .style(style::bare_input(t));
        let action = if self.request.is_some() {
            self.icon_action(
                Icon::Square,
                "Stop",
                "Stop the reply",
                Variant::Secondary,
                Some(Message::Cancel),
            )
        } else {
            self.icon_action(
                Icon::ArrowUp,
                "Send",
                "Send",
                Variant::Primary,
                (!self.loading && (!self.input.trim().is_empty() || self.attachment.is_some()))
                    .then_some(Message::Send),
            )
        };
        let surface = self.surface();
        // The send button springs in once there is something to send, and pops into Stop.
        let action = appear(action)
            .look(self.fx.send_look())
            .veil(surface, 999.0)
            .clip(0.0);
        // The sent text lifts out of the field as the field clears. Always a stack, so the
        // field keeps its focus when the ghost comes and goes.
        let ghost: Element<'_, Message> = match ghost {
            Some((typed, look)) => appear(
                container(
                    text(typed.to_owned())
                        .size(14)
                        .wrapping(text::Wrapping::None),
                )
                .padding([8, 6])
                .width(Length::Fill),
            )
            .look(look)
            .veil(surface, 0.0)
            .clip(0.0)
            .into(),
            None => Space::new().into(),
        };
        let input = stack![input, ghost].width(Length::Fill);
        // A filled capsule, like a message field on a phone: no outline, a round send.
        body = body.push(
            container(row![input, action].spacing(8).align_y(Alignment::Center))
                .padding(Padding {
                    top: 4.0,
                    bottom: 4.0,
                    left: 12.0,
                    right: 4.0,
                })
                .style(style::tile(self.surface(), 999.0)),
        );
        let idle = self.request.is_none() && !self.loading;
        let mut footer = row![self.model_switcher(), self.context_selector()]
            .spacing(2)
            .align_y(Alignment::Center);
        if self.attachment.is_none() {
            footer = footer.push(self.small_button(
                Icon::ClipboardPaste,
                "Paste clipboard",
                "Ask about the clipboard",
                Message::AskClipboard,
            ));
        }
        let (mic_word, mic_tip) = match self.dictation.phase {
            dictation::Phase::Listening => ("Stop", "Finish dictating"),
            _ => ("Dictate", "Dictate into the prompt"),
        };
        footer = footer.push(self.small_button(
            Icon::Mic,
            mic_word,
            mic_tip,
            Message::Dictation(dictation::Action::MicButton),
        ));
        footer = footer.push(self.small_button(
            Icon::MessagesSquare,
            "All chats",
            "All chats",
            Message::ShowChats,
        ));
        if idle && self.can_start_new_chat() {
            footer = footer.push(self.small_button(
                Icon::MessageSquarePlus,
                "New chat",
                "New chat (Ctrl+N)",
                Message::NewChat,
            ));
        }
        // Word fallbacks can need another line at the 480 px panel width.
        body.push(footer.wrap()).into()
    }

    /// The chat's model under the prompt; a menu of profiles once any are saved.
    fn model_switcher(&self) -> Element<'_, Message> {
        let t = self.tokens();
        if self.config.profiles.is_empty() {
            return self.tip(
                container(
                    text(fit_line(&self.badge_text(), 24).into_owned())
                        .size(12)
                        .wrapping(text::Wrapping::None),
                )
                .max_width(180)
                .clip(true)
                .padding([5, 12])
                .style(style::chip(t, self.surface())),
                "Current model",
            );
        }
        let options = self.profile_options();
        let selected = options.iter().find(|o| o.id == self.chat.profile).cloned();
        container(
            pick_list(options, selected, |option| Message::PickProfile(option.id))
                .placeholder("Profile removed")
                .text_size(12)
                .padding([5, 12])
                .width(156)
                .style(style::chip_select(t, self.surface()))
                .menu_style(style::menu(t)),
        )
        .clip(true)
        .into()
    }

    fn context_selector(&self) -> Element<'_, Message> {
        let t = self.tokens();
        self.tip(
            pick_list(
                ContextMode::ALL,
                Some(self.config.context),
                Message::SetContext,
            )
            .text_size(12)
            .padding([5, 12])
            .style(style::chip_select(t, self.surface()))
            .menu_style(style::menu(t)),
            "How much of this chat is sent",
        )
    }

    /// The clipboard text waiting to go with the next prompt, and where it will go.
    fn attachment_card(&self) -> Option<Element<'_, Message>> {
        let t = self.tokens();
        let (text_value, cut) = self.attachment.as_ref()?;
        let size = if text_value.len() < 1024 {
            format!("{} bytes", text_value.len())
        } else {
            format!("{:.1} KB", text_value.len() as f32 / 1024.0)
        };
        let heading = if *cut {
            format!("Clipboard text · {size} (cut to fit)")
        } else {
            format!("Clipboard text · {size}")
        };
        let preview: String = text_value
            .lines()
            .take(3)
            .map(|line| model::clip_chars(line, 80))
            .collect::<Vec<_>>()
            .join("\n");
        Some(
            container(
                column![
                    row![
                        prose(heading).size(12).font(MEDIUM).width(Length::Fill),
                        self.small_button(Icon::X, "Remove", "Remove", Message::RemoveAttachment),
                    ]
                    .align_y(Alignment::Center),
                    prose(preview).size(12).color(t.muted_foreground),
                    prose(format!("Sends with your question to {}", self.badge_text()))
                        .size(11)
                        .color(t.muted_foreground),
                ]
                .spacing(4),
            )
            .padding([8, 12])
            .width(Length::Fill)
            .style(style::card(t, t.background))
            .into(),
        )
    }

    /// Three dots in a wave while Bloop waits for the first word; still under reduce motion.
    fn typing_dots(&self) -> Element<'_, Message> {
        let t = self.tokens();
        let at = if self.reduce_motion() {
            0.25
        } else {
            self.now.saturating_duration_since(self.born).as_secs_f32()
        };
        canvas(chat_motion::Dots {
            t: at,
            color: t.muted_foreground,
        })
        .width(chat_motion::DOTS_SIZE.width)
        .height(chat_motion::DOTS_SIZE.height)
        .into()
    }

    /// Copy under every finished reply; Retry and Edit under the last one too.
    /// Hidden while a reply streams or types out.
    fn reply_actions(&self, index: usize, turn: &Turn) -> Option<Element<'_, Message>> {
        let last = index + 1 == self.turns.len();
        if last && (self.request.is_some() || self.reveal.is_some()) {
            return None;
        }
        let mut actions = row![].spacing(2).align_y(Alignment::Center);
        if !turn.assistant.is_empty() {
            let copied = self.copied.as_deref() == Some(turn.assistant.as_str());
            let button = if copied {
                self.small_button(
                    Icon::Check,
                    "Copied",
                    "Copied",
                    Message::CopyCode(turn.assistant.clone()),
                )
            } else {
                self.small_button(
                    Icon::Copy,
                    "Copy",
                    "Copy reply",
                    Message::CopyCode(turn.assistant.clone()),
                )
            };
            // The check pops in after a copy, and the copy icon back once it expires.
            actions = actions.push(
                appear(button)
                    .look(self.fx.copy_look(&turn.assistant))
                    .veil(self.notch_fill(), style::RADIUS)
                    .clip(0.0),
            );
        }
        if last && !self.loading {
            actions = actions
                .push(self.small_button(Icon::RotateCcw, "Retry", "Retry", Message::Retry))
                .push(self.small_button(
                    Icon::Pencil,
                    "Edit",
                    "Edit your message",
                    Message::EditLast,
                ));
        }
        Some(actions.into())
    }

    /// A quiet icon button for actions under replies and the prompt, `word` until the icon
    /// font loads, with `tip` on hover.
    fn small_button<'a>(
        &self,
        icon: Icon,
        word: &'a str,
        tip: &'a str,
        message: Message,
    ) -> Element<'a, Message> {
        self.small_button_maybe(icon, word, tip, Some(message))
    }

    /// `small_button`, disabled when `message` is `None`.
    fn small_button_maybe<'a>(
        &self,
        icon: Icon,
        word: &'a str,
        tip: &'a str,
        message: Option<Message>,
    ) -> Element<'a, Message> {
        let t = self.tokens();
        let label = if self.icons_ready {
            text(icon.codepoint().to_string())
                .font(icons::FONT)
                .size(13)
        } else {
            text(word).size(12)
        };
        let button = button(label.color(t.muted_foreground))
            .padding(if self.icons_ready { [3, 6] } else { [2, 8] })
            .style(style::btn_calm(t, Variant::Ghost, style::RADIUS))
            .on_press_maybe(message);
        self.tip(self.glow(button, style::RADIUS), tip)
    }

    /// Provider, endpoint and model fields, shared by Settings and setup.
    fn model_fields(&self) -> widget::Column<'_, Message> {
        let t = self.tokens();
        let mut fields = column![field(
            "Provider",
            self.glow(
                pick_list(
                    Provider::ALL,
                    Some(self.draft_config.provider),
                    Message::Provider,
                )
                .padding([10, 14])
                .text_size(15)
                .width(Length::Fill)
                .style(style::select(t))
                .menu_style(style::menu(t)),
                style::RADIUS
            ),
        ),]
        .spacing(16);
        if self.draft_config.provider == Provider::ChatGpt {
            return fields.push(self.chatgpt_fields());
        }
        if !self.draft_config.provider.is_cli() {
            fields = fields.push(field(
                "Endpoint base URL",
                self.input(
                    self.draft_config.provider.default_endpoint(),
                    &self.draft_config.endpoint,
                    Message::Endpoint,
                ),
            ));
        }
        fields = fields.push(field(
            "Model",
            self.input(
                if self.draft_config.provider.is_cli() {
                    "Leave blank for the CLI's default"
                } else {
                    "qwen3:4b"
                },
                &self.draft_config.model,
                Message::Model,
            ),
        ));
        if let Some(key) = self.key_field() {
            fields = fields.push(key);
        }
        fields
    }

    fn chatgpt_fields(&self) -> Element<'_, Message> {
        let t = self.tokens();
        let enabled = self.chatgpt_can_manage();
        let summary = if self.chatgpt.signed_in {
            let account = self.chatgpt.account.as_deref().unwrap_or("ChatGPT account");
            if self.chatgpt.plan_enabled {
                format!("Using ChatGPT plan · {account}")
            } else {
                format!("Signed in as {account}. ChatGPT plan usage is off.")
            }
        } else {
            "Use your ChatGPT plan in Bloop.".into()
        };
        let mut actions = row![].spacing(8);
        if self.chatgpt_cancel.is_some() {
            actions = actions.push(self.icon_action(
                Icon::X,
                "Cancel",
                "Cancel ChatGPT sign-in",
                Variant::Outline,
                Some(Message::ChatGptCancel),
            ));
        } else if self.chatgpt.signed_in {
            let label = if self.chatgpt.plan_enabled {
                "Reconnect"
            } else {
                "Enable ChatGPT plan usage"
            };
            actions = actions
                .push(
                    self.button(label, Variant::Outline)
                        .on_press_maybe(enabled.then_some(Message::ChatGptSignIn(false))),
                )
                .push(
                    self.button("Sign out", Variant::Outline)
                        .on_press_maybe(enabled.then_some(Message::ChatGptSignOut)),
                );
        } else {
            actions = actions.push(
                self.button("Continue with ChatGPT", Variant::Primary)
                    .on_press_maybe(
                        (enabled && cfg!(windows)).then_some(Message::ChatGptSignIn(false)),
                    ),
            );
            if self.chatgpt.registered {
                actions = actions.push(
                    self.button("Use another account", Variant::Outline)
                        .on_press_maybe(enabled.then_some(Message::ChatGptSignIn(true))),
                );
            }
        }
        if self.chatgpt.registered {
            actions = actions.push(
                self.button("Manage usage", Variant::Ghost)
                    .on_press(Message::OpenLink(chatgpt::USAGE_URL.into())),
            );
        }
        let mut fields = column![
            prose(summary).size(14),
            text("ChatGPT receives your prompt and recent chat context.")
                .size(12)
                .color(t.muted_foreground),
            actions.wrap(),
        ]
        .spacing(10);
        if !self.chatgpt_notice.is_empty() {
            fields = fields.push(prose(&self.chatgpt_notice).size(13));
        }
        if self.chatgpt.plan_enabled {
            let slug = self.draft_config.model.trim();
            let mut models = vec![ChatGptModel {
                slug: String::new(),
                display_name: "Automatic".into(),
            }];
            models.extend(self.chatgpt_models.iter().cloned());
            if !models.iter().any(|model| model.slug == slug) {
                models.push(ChatGptModel {
                    slug: slug.into(),
                    display_name: slug.into(),
                });
            }
            let selected = models.iter().find(|model| model.slug == slug).cloned();
            fields = fields.push(field(
                "Model",
                row![
                    self.glow(
                        pick_list(models, selected, |model| Message::Model(model.slug))
                            .padding([10, 14])
                            .text_size(15)
                            .width(Length::Fill)
                            .style(style::select(t))
                            .menu_style(style::menu(t)),
                        style::RADIUS
                    ),
                    self.icon_action(
                        Icon::RefreshCw,
                        "Refresh models",
                        "Refresh the model list",
                        Variant::Outline,
                        enabled.then_some(Message::ChatGptRefreshModels),
                    ),
                ]
                .align_y(Alignment::Center)
                .spacing(8),
            ));
        }
        fields.into()
    }
}

/// Text size of the pill's status.
const PILL_TEXT: f32 = 12.0;
/// A generous average advance of Segoe UI at [`PILL_TEXT`], in pixels per character.
const PILL_CHAR: f32 = 5.6;

/// An icon-font glyph `size` pixels tall. With a `scale` it is drawn at that scale inside
/// a fixed box the size of a full glyph, at rest too, so the button around it keeps still
/// while it shrinks and grows.
fn icon_glyph<'a>(icon: Icon, size: f32, scale: Option<f32>) -> Element<'a, Message> {
    let glyph = text(icon.codepoint().to_string()).font(icons::FONT);
    let Some(scale) = scale else {
        return glyph.size(size).into();
    };
    glyph
        .size(size * scale.max(0.05))
        .line_height(text::LineHeight::default().to_absolute(size.into()))
        .width(size)
        .center()
        .into()
}

fn notch_reveal(shape: Shape, size: Size, target: Size) -> f32 {
    let fit = |now: f32, goal: f32| {
        if shape == Shape::Expanded {
            now.min(goal) / now.max(goal).max(1.0)
        } else {
            now / goal.max(1.0)
        }
    };
    if size == target {
        return 1.0;
    }
    let fit = fit(size.width, target.width).min(fit(size.height, target.height));
    let progress = ((fit - 0.55) / 0.45).clamp(0.0, 1.0);
    progress * progress * (3.0 - 2.0 * progress)
}

/// How many characters of status fit beside the mascot (and the wordmark) in a pill of
/// `width`: the pill's padding, the 26 px mascot, the gaps and the ~38 px wordmark.
fn pill_chars(width: f32, wordmark: bool) -> usize {
    let used = COMPACT_SHOULDER * 2.0 + 28.0 + 26.0 + if wordmark { 16.0 + 38.0 } else { 8.0 };
    ((width - used).max(0.0) / PILL_CHAR) as usize
}

/// `line` on one line of at most `max` characters, ending in "…" when it was cut.
fn fit_line(line: &str, max: usize) -> std::borrow::Cow<'_, str> {
    let mut lines = line.lines();
    let line = lines.next().unwrap_or_default();
    let more = lines.next().is_some();
    if !more && line.chars().count() <= max {
        return line.into();
    }
    let kept: String = line.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", kept.trim_end()).into()
}

/// Room left under the open panel on a work area too short for it, so its rounded bottom
/// stays clear of the taskbar.
const PANEL_GAP: f32 = 8.0;
/// The panel gives up its gap before it shrinks below this; it never grows past the work
/// area, though, since the native window is cut there.
const MIN_PANEL_HEIGHT: f32 = 260.0;

/// The open panel's height: `full`, or less when the work area is too short for it. The
/// work area is a hard ceiling: the native window, the canvas and the region all stop there.
fn panel_height(full: f32, work: Option<f32>) -> f32 {
    match work {
        Some(work) if work - PANEL_GAP < full => (work - PANEL_GAP)
            .max(MIN_PANEL_HEIGHT.min(full))
            .min(work)
            .max(0.0),
        _ => full,
    }
}

/// The window's height: the full panel, or the work area when that's shorter. Never less
/// than the panel, since the panel is capped by the same work area.
/// Room around the widest, tallest panel for the opening bounce to overshoot into.
const OVERSHOOT_ROOM: f32 = 24.0;

/// The window before the work area cuts it: the widest panel plus the bounce's room.
fn full_canvas() -> (f32, f32) {
    let (w, h) = NotchWidth::L.panel();
    (w + OVERSHOOT_ROOM, h + OVERSHOOT_ROOM)
}

fn canvas_height(full: f32, work: Option<f32>) -> f32 {
    work.map_or(full, |work| work.min(full).max(0.0))
}

/// Whether the conversation sticks to its end while a reply grows. Only a change of scroll
/// offset (the user's wheel or scrollbar, or our own snap) decides; content growing under
/// a still offset doesn't, so a reply streaming in never unsticks it by itself.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Follow {
    stick: bool,
    offset: Option<f32>,
}

impl Default for Follow {
    fn default() -> Self {
        Self {
            stick: true,
            offset: None,
        }
    }
}

impl Follow {
    /// Within this many pixels of the end still counts as at the end.
    const SLACK: f32 = 24.0;

    /// `offset` is compared with the last offset that decided, not the last one seen, so
    /// many sub-pixel steps still add up to a move.
    fn on_scroll(&mut self, offset: f32, visible: f32, content: f32) {
        let moved = self.offset.is_none_or(|last| (last - offset).abs() > 0.5);
        if moved {
            self.stick = content - (offset + visible) <= Self::SLACK;
            self.offset = Some(offset);
        }
    }
}

/// Text the user or the outside world wrote: names, model ids, URLs, paths and errors.
/// It wraps between words, and inside a word too long for the line (a URL, a path), so
/// it never runs out of its bubble, card or window.
pub(crate) fn prose<'a>(content: impl text::IntoFragment<'a>) -> widget::Text<'a> {
    text(content).wrapping(PROSE_WRAPPING)
}

const PROSE_WRAPPING: text::Wrapping = text::Wrapping::WordOrGlyph;

/// `inner` placed `rect.x` from the left of the canvas, top-aligned.
fn place(rect: iced::Rectangle, inner: Element<'_, Message>) -> Element<'_, Message> {
    column![row![Space::new().width(rect.x), inner]]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

/// How much the compact pill grows while the pointer rests on it: wider and a touch taller,
/// like a key that rises to meet the finger.
const HOVER_SWELL: Size = Size::new(6.0, 2.0);

/// How long the pointer rests on a control before its tooltip shows. Iced redraws once
/// when the time is up, so waiting costs nothing while idle.
const TOOLTIP_DELAY: Duration = Duration::from_millis(700);
/// How long a copy button shows its check.
const COPIED_FOR: Duration = Duration::from_millis(1200);
/// Space between a control and the tooltip below it, in logical pixels.
const TOOLTIP_GAP: f32 = 4.0;

fn field<'a>(label: &'a str, control: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    column![text(label).size(13).font(MEDIUM), control.into()]
        .spacing(6)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use bloop::config::{Accent, NotchPosition, NotchWidth, ReduceMotion};
    use bloop::launch::Launch;
    use bloop::motion::Feel;
    use bloop::onboarding::{Choice, Step};
    use bloop::update::{Release, Version};

    fn loaded_msg(result: Result<storage::Loaded, String>) -> Message {
        Message::Loaded(Box::new(result))
    }

    fn ready() -> Island {
        let (mut app, _) = Island::new(Launch::Manual);
        app.window = Some(window::Id::unique());
        app.loading = false;
        // The startup companion load has finished too.
        app.companion.running = false;
        app.storage_disabled = true;
        // Tests don't run as an AppImage; behave like a copy that can install updates.
        app.can_self_update = || true;
        app
    }

    fn hover(app: &mut Island) {
        let _ = app.present(Event::CursorEntered);
        let _ = app.present_at(Event::Tick, Instant::now() + Duration::from_secs(1));
        assert_eq!(app.presence.state(), State::Hover);
    }

    #[test]
    fn the_pill_opens_the_slides_and_the_shortcut_opens_the_chat() {
        let mut app = ready();
        hover(&mut app);
        let _ = app.update(Message::OpenClick);
        assert!(app.is_open());
        assert_eq!(app.slides.panel, slides::Panel::Slides);
        let slides = app.size_for(Shape::Expanded);
        assert!(
            slides.height < 260.0,
            "the slides panel is compact: {slides:?}"
        );
        let _ = app.update(Message::Slides(slides::Action::OpenChat));
        assert_eq!(app.slides.panel, slides::Panel::Chat);
        assert!(app.size_for(Shape::Expanded).height > slides.height);
        let _ = app.update(Message::Toggle);
        assert!(!app.is_open());
        // The shortcut (and "Hey bloop", which uses it) goes straight to the chat.
        let _ = app.update(Message::Toggle);
        assert!(app.is_open());
        assert_eq!(app.slides.panel, slides::Panel::Chat);
    }

    #[test]
    fn clicking_a_peek_opens_what_it_is_about() {
        let mut app = ready();
        let _ = app.notify(live::Notice::Reminder, "Reminder: stretch".into());
        let _ = app.update(Message::OpenClick);
        assert_eq!(app.slides.panel, slides::Panel::Slides);
        let _ = app.update(Message::Toggle);
        let _ = app.notify(live::Notice::Error, "Reply failed".into());
        let _ = app.update(Message::OpenClick);
        assert!(app.is_open());
        assert_eq!(app.slides.panel, slides::Panel::Chat);
    }

    #[test]
    fn slides_wrap_and_only_the_now_slide_ticks_or_fetches_weather() {
        let mut app = ready();
        hover(&mut app);
        let _ = app.update(Message::OpenClick);
        assert!(app.clock_ticking());
        // Weather is off by default: nothing is fetched.
        assert!(!app.slides.weather_busy);
        let _ = app.update(Message::SlideKey(app.window.unwrap(), -1));
        assert_eq!(app.slides.slide, slides::SLIDES - 1);
        assert!(!app.clock_ticking());
        let _ = app.update(Message::Slides(slides::Action::Step(1)));
        assert_eq!(app.slides.slide, 0);
        // On, with a place: opening the Now slide asks once, then the reading stays fresh.
        app.config.weather = true;
        app.config.weather_place = Some(bloop::weather::Place {
            latitude: 48.2,
            longitude: 16.4,
            city: "Vienna".into(),
        });
        let _ = app.update(Message::Slides(slides::Action::Show(1)));
        assert!(!app.slides.weather_busy, "not on the Now slide");
        let _ = app.update(Message::Slides(slides::Action::Show(0)));
        assert!(app.slides.weather_busy);
        let reading = bloop::weather::Weather {
            temperature: 4.0,
            code: 3,
            day: true,
        };
        let _ = app.update(Message::Slides(slides::Action::Weather(Ok(reading))));
        assert!(!app.slides.weather_busy);
        let _ = app.update(Message::Slides(slides::Action::Show(0)));
        assert!(
            !app.slides.weather_busy,
            "a fresh reading isn't fetched again"
        );
        // Closed: no clock.
        let _ = app.update(Message::Toggle);
        assert!(!app.clock_ticking());
    }

    #[test]
    fn a_new_day_reloads_habits_before_they_are_shown_or_ticked() {
        let mut app = ready();
        let today =
            bloop::companion::day_start(bloop::model::unix_seconds(), platform::utc_offset_secs());
        app.companion.loaded_day = Some(today);
        let _ = app.update(Message::ShowPage(AppPage::Today));
        assert_eq!(app.companion.loaded_day, Some(today), "same day: no reload");
        // Left running overnight: opening a page asks for today's data.
        app.companion.loaded_day = Some(today - 86_400);
        let _ = app.update(Message::ShowPage(AppPage::Today));
        assert_eq!(app.companion.loaded_day, None, "reload requested");
        // A tick on yesterday's data reloads instead of recording today.
        app.companion.loaded_day = Some(today - 86_400);
        let _ = app.update(Message::Companion(companion::Action::Apply(
            bloop::companion::Change::ToggleHabit(1),
        )));
        let _ = app.update(Message::Companion(companion::Action::Loaded(Ok(
            Default::default(),
        ))));
        assert_eq!(app.companion.loaded_day, Some(today));
    }

    #[test]
    fn dictation_from_the_controls_slide_lands_in_the_visible_chat() {
        let mut app = ready();
        hover(&mut app);
        let _ = app.update(Message::OpenClick);
        assert_eq!(app.slides.panel, slides::Panel::Slides);
        app.dictation.prompt = true;
        app.dictation.phase = dictation::Phase::Transcribing;
        let _ = app.update(Message::Dictation(dictation::Action::Transcribed(Ok(
            "hello there".into(),
        ))));
        assert_eq!(app.input, "hello there");
        assert_eq!(app.slides.panel, slides::Panel::Chat);
    }

    #[test]
    fn turning_weather_back_on_fetches_with_the_saved_place() {
        let mut app = ready();
        hover(&mut app);
        let _ = app.update(Message::OpenClick);
        app.config.weather_place = Some(bloop::weather::Place {
            latitude: 1.0,
            longitude: 2.0,
            city: String::new(),
        });
        let _ = app.update(Message::Slides(slides::Action::SetWeather(true)));
        assert!(
            app.slides.weather_busy,
            "fetches without asking for the place again"
        );
    }

    #[test]
    fn companion_changes_run_one_at_a_time_in_order() {
        let mut app = ready();
        let loaded = || Message::Companion(companion::Action::Loaded(Ok(Default::default())));
        assert!(!app.companion.running);
        for name in ["walk", "read"] {
            let _ = app.update(Message::Companion(companion::Action::Apply(
                bloop::companion::Change::AddHabit(name.into()),
            )));
        }
        assert!(app.companion.running);
        // The first result starts the queued second change instead of racing it.
        let _ = app.update(loaded());
        assert!(
            app.companion.running,
            "the second change runs after the first"
        );
        let _ = app.update(loaded());
        assert!(!app.companion.running);
    }

    #[test]
    fn quitting_waits_for_queued_companion_changes() {
        let mut app = ready();
        let loaded = || Message::Companion(companion::Action::Loaded(Ok(Default::default())));
        let _ = app.update(loaded());
        for name in ["walk", "read"] {
            let _ = app.update(Message::Companion(companion::Action::Apply(
                bloop::companion::Change::AddHabit(name.into()),
            )));
        }
        let _ = app.update(Message::Quit);
        assert!(app.quitting);
        assert!(!app.idle_storage(), "companion changes still pending");
        // Their results are still handled while quitting, and run the rest of the queue.
        let _ = app.update(loaded());
        assert!(app.companion.running, "the queued change runs before exit");
        let _ = app.update(loaded());
        assert!(app.idle_storage());
    }

    #[test]
    fn a_rejected_note_keeps_its_draft() {
        let mut app = ready();
        let long = "x".repeat(bloop::companion::MAX_TEXT + 1);
        app.companion.note_input = long.clone();
        let _ = app.update(Message::Companion(companion::Action::AddNote));
        assert_eq!(app.companion.note_input, long);
        assert!(!app.companion.error.is_empty());
        assert!(!app.companion.running, "nothing was sent");
    }

    #[test]
    fn a_deferred_update_resumes_when_companion_work_finishes() {
        let mut app = ready();
        let _ = app.update(Message::Companion(companion::Action::Apply(
            bloop::companion::Change::AddHabit("walk".into()),
        )));
        app.install_after_save = true;
        let _ = app.update(Message::Companion(companion::Action::Loaded(Ok(
            Default::default(),
        ))));
        assert!(!app.install_after_save, "the install was picked up again");
    }

    #[test]
    fn weather_without_a_place_retries_the_lookup_on_the_now_slide() {
        let mut app = ready();
        app.config.weather = true;
        hover(&mut app);
        let _ = app.update(Message::OpenClick);
        assert!(app.slides.weather_busy, "looks the place up again");
        let _ = app.update(Message::Slides(slides::Action::Located(Err(
            "offline".into()
        ))));
        let _ = app.update(Message::Slides(slides::Action::Show(0)));
        assert!(
            !app.slides.weather_busy,
            "after a failure it waits for Try again"
        );
    }

    #[test]
    fn notifications_keep_their_icon_and_plain_peeks_stay_plain() {
        let mut app = ready();
        let _ = app.notify(live::Notice::Reminder, "Reminder: stretch".into());
        assert_eq!(app.presence.message(), Some("Reminder: stretch"));
        assert_eq!(app.notice_for("Reminder: stretch"), live::Notice::Reminder);
        assert!(
            app.live_pill().is_some(),
            "a tagged notice gets the icon pill"
        );
        assert_eq!(app.notice_for("All done"), live::Notice::Done);
        assert_eq!(app.notice_for("I'm up here!"), live::Notice::Plain);
        // Only a handful are remembered.
        for i in 0..20 {
            let _ = app.notify(live::Notice::Done, format!("note {i}"));
        }
        assert!(app.notices.len() <= 6);
        assert_eq!(app.notice_for("Reminder: stretch"), live::Notice::Plain);
    }

    #[test]
    fn live_activities_tick_only_while_something_is_live() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        assert!(!app.live_animating(), "idle sliver draws nothing");
        app.now_playing.track = Some(platform::Track {
            title: "Song".into(),
            playing: true,
            ..Default::default()
        });
        assert!(!app.live_animating(), "the sliver never animates");
        let _ = app.present(Event::CursorEntered);
        let _ = app.present_at(Event::Tick, Instant::now() + Duration::from_secs(1));
        assert_eq!(app.presence.shape(), Shape::Compact);
        assert!(app.live_animating(), "equalizer on the hover pill");
        assert!(app.live_pill().is_some());
        app.now_playing.track.as_mut().unwrap().playing = false;
        assert!(!app.live_animating(), "paused music is still");
        app.dictation.phase = dictation::Phase::Listening;
        assert!(app.live_animating());
        assert!(app.live_pill().is_some(), "dictation takes over the pill");
        app.config.reduce_motion = ReduceMotion::On;
        app.dictation.phase = dictation::Phase::Transcribing;
        assert!(!app.live_animating(), "reduce motion keeps the dots still");
    }

    #[test]
    fn dictation_bubble_waits_for_its_window_on_first_use() {
        let mut app = ready();
        app.dictation.phase = dictation::Phase::Starting;
        let _ = app.update(Message::Dictation(dictation::Action::Started(Ok(()))));
        let id = app
            .dictation
            .bubble
            .expect("the bubble window is being made");
        // Another action before the window exists must not mark it shown.
        let _ = app.update(Message::Dictation(dictation::Action::Hotkey {
            prompt: true,
            pressed: true,
        }));
        assert!(!app.dictation.bubble_shown);
        let _ = app.update(Message::BubbleOpened(id));
        assert!(app.dictation.bubble_shown, "shown once its window exists");
    }

    #[test]
    fn dictation_bubble_shows_only_when_typing_into_another_app() {
        let mut app = ready();
        let bubble = window::Id::unique();
        app.dictation.bubble = Some(bubble);
        app.dictation.bubble_ready = true;
        // Dictating into the prompt: the notch is already open, so no bubble.
        app.dictation.prompt = true;
        let _ = app.update(Message::Dictation(dictation::Action::Started(Ok(()))));
        assert!(!app.dictation.bubble_shown);
        // Into the app in front: shown while listening and transcribing.
        app.dictation.phase = dictation::Phase::Starting;
        app.dictation.prompt = false;
        let _ = app.update(Message::Dictation(dictation::Action::Started(Ok(()))));
        assert!(app.dictation.bubble_shown);
        assert_eq!(app.view(bubble).as_widget().size().width, Length::Fill);
        app.dictation.phase = dictation::Phase::Transcribing;
        let _ = app.update(Message::Dictation(dictation::Action::Transcribed(Ok(
            String::new(),
        ))));
        assert!(!app.dictation.bubble_shown, "hidden once the words are in");
        let _ = app.update(Message::WindowClosed(bubble));
        assert_eq!(app.dictation.bubble, None);
    }

    #[test]
    fn context_changes_apply_and_queue_a_save_without_saving_model_edits() {
        let mut app = ready();
        app.storage_disabled = false;
        app.db_path = Some(PathBuf::from("unused-context-test.sqlite3"));
        app.saving = true;
        app.draft_config.model = "unsaved-model".into();
        for mode in ContextMode::ALL {
            let _ = app.update(Message::SetContext(mode));
            assert_eq!(app.config.context, mode);
            assert_eq!(app.draft_config.context, mode);
            assert_eq!(app.draft_config.model, "unsaved-model");
            assert_eq!(app.settings_to_save().unwrap().context, mode);
            assert!(
                matches!(app.jobs.back(), Some(jobs::Job::Save { config, .. })
                if config.context == mode && config.model != "unsaved-model")
            );
        }
    }

    #[test]
    fn pasted_key_fills_only_the_matching_server_and_profile() {
        let mut app = ready();
        app.draft_config.provider = Provider::OpenAi;
        app.key_status = KeySource::None;
        let endpoint = app.draft_config.endpoint.clone();
        let pasted = |provider, endpoint, profile, value: Option<&str>| {
            Message::KeyPasted(provider, endpoint, profile, value.map(str::to_owned))
        };
        let _ = app.update(pasted(
            Provider::OpenAi,
            endpoint.clone(),
            ProfileEdit::Default,
            Some(" sk-test\r\n"),
        ));
        assert_eq!(app.key_draft, "sk-test");
        for message in [
            pasted(
                Provider::Unsloth,
                endpoint.clone(),
                ProfileEdit::Default,
                Some("wrong-provider"),
            ),
            pasted(
                Provider::OpenAi,
                "https://other.example".into(),
                ProfileEdit::Default,
                Some("wrong-server"),
            ),
            pasted(
                Provider::OpenAi,
                endpoint.clone(),
                ProfileEdit::Existing(1),
                Some("wrong-profile"),
            ),
            pasted(
                Provider::OpenAi,
                endpoint.clone(),
                ProfileEdit::Default,
                None,
            ),
        ] {
            let _ = app.update(message);
            assert_eq!(app.key_draft, "sk-test");
        }
        app.key_status = KeySource::Environment;
        let _ = app.update(pasted(
            Provider::OpenAi,
            endpoint,
            ProfileEdit::Default,
            Some("ignored"),
        ));
        assert_eq!(app.key_draft, "sk-test");
    }

    #[test]
    fn cancellation_rejects_queued_chunks_and_completion() {
        let mut app = ready();
        app.input = "hello".into();
        let _task = app.update(Message::Send);
        let id = app.request_id;
        let _ = app.update(Message::Chunk(id, StreamEvent::Delta("partial".into())));
        let _ = app.update(Message::Cancel);
        let _ = app.update(Message::Chunk(id, StreamEvent::Delta("stale".into())));
        let _ = app.update(Message::Finished(id, Ok(())));
        assert_eq!(app.turns[0].assistant, "partial");
        assert!(!app.turns[0].complete);
        assert!(app.request.is_none());
    }

    #[test]
    fn stopping_a_stream_keeps_its_text_without_spare_buffer_capacity() {
        for completion in [Some(Ok(())), Some(Err("connection lost".into())), None] {
            let mut app = ready();
            app.input = "hello".into();
            let _stream = app.update(Message::Send);
            let id = app.request_id;
            let text = "A partially revealed response";
            let _ = app.update(Message::Chunk(id, StreamEvent::Delta(text.into())));
            app.turns[0].assistant.reserve(64 * 1024);
            let reserved = app.turns[0].assistant.capacity();
            let end = completion.map_or(Message::Cancel, |result| Message::Finished(id, result));
            let _ = app.update(end);

            assert_eq!(app.turns[0].assistant, text);
            assert!(app.turns[0].assistant.capacity() < reserved);
        }
    }

    /// Sends `prompt` and finishes its reply with `reply`.
    fn exchange(app: &mut Island, prompt: &str, reply: &str) {
        app.input = prompt.into();
        let _task = app.update(Message::Send);
        let id = app.request_id;
        let _ = app.update(Message::Chunk(id, StreamEvent::Delta(reply.into())));
        let _ = app.update(Message::Finished(id, Ok(())));
        app.finish_reveal();
    }

    #[test]
    fn retry_replaces_the_last_turn() {
        let mut app = ready();
        exchange(&mut app, "first", "one");
        exchange(&mut app, "second", "bad");
        let _task = app.update(Message::Retry);
        assert_eq!(app.turns.len(), 2);
        assert_eq!(app.turns[1].user, "second");
        assert!(app.turns[1].assistant.is_empty());
        assert!(app.request.is_some());
        assert_eq!(app.replies.len(), app.turns.len());
    }

    #[test]
    fn edit_and_resend_replaces_the_last_turn_and_cancel_keeps_it() {
        let mut app = ready();
        exchange(&mut app, "first", "one");
        exchange(&mut app, "secnd", "huh?");
        let _ = app.update(Message::EditLast);
        assert!(app.editing);
        assert_eq!(app.input, "secnd");
        let _ = app.update(Message::CancelEdit);
        assert!(!app.editing && app.input.is_empty());
        assert_eq!(app.turns[1].assistant, "huh?");

        let _ = app.update(Message::EditLast);
        app.input = "second".into();
        let _task = app.update(Message::Send);
        assert!(!app.editing);
        assert_eq!(app.turns.len(), 2);
        assert_eq!(app.turns[1].user, "second");
    }

    #[test]
    fn retry_and_edit_are_ignored_while_streaming() {
        let mut app = ready();
        app.input = "hello".into();
        let _task = app.update(Message::Send);
        let _ = app.update(Message::Retry);
        let _ = app.update(Message::EditLast);
        assert_eq!(app.turns.len(), 1);
        assert!(!app.editing);
    }

    /// Feeds frames 1/60 s apart starting at `from`; returns the time after the last one.
    fn run_frames(app: &mut Island, from: Instant, count: u32) -> Instant {
        let mut at = from;
        for _ in 0..count {
            let _ = app.update(Message::Frame(at));
            at += Duration::from_micros(16_667);
        }
        at
    }

    #[test]
    fn animation_can_reverse_and_stops_at_rest() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        assert_eq!(app.size(), app.size_for(Shape::Sliver));
        let _ = app.present(Event::Shortcut);
        assert!(app.animating());
        let t = run_frames(&mut app, Instant::now(), 6);
        let panel = app.size_for(Shape::Expanded);
        let mid = app.size();
        assert!(mid.height > 5.0 && mid.height < panel.height, "{mid:?}");
        let _ = app.present(Event::Shortcut);
        // Momentum carries on for a moment: no jump back.
        let t = run_frames(&mut app, t, 1);
        assert!(app.size().height >= mid.height - 0.5, "{:?}", app.size());
        run_frames(&mut app, t, 180);
        assert_eq!(app.size(), app.size_for(Shape::Sliver));
        assert!(!app.animating());
    }

    #[test]
    fn window_is_always_the_widest_canvas() {
        let mut app = ready();
        for width in NotchWidth::ALL {
            app.config.notch_width = width;
            assert_eq!(
                app.canvas_size(),
                Size::new(600.0 + OVERSHOOT_ROOM, 580.0 + OVERSHOOT_ROOM),
                "{width:?}"
            );
        }
    }

    #[test]
    fn shrinking_width_while_open_keeps_the_notch_inside_the_canvas() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        app.config.notch_width = NotchWidth::L;
        let _ = app.present(Event::Shortcut);
        run_frames(&mut app, Instant::now(), 120);
        let _ = app.update(Message::SetNotchWidth(NotchWidth::S));
        let mut at = Instant::now();
        for _ in 0..60 {
            let rect = app.notch_rect();
            assert!(
                rect.x >= 0.0 && rect.x + rect.width <= app.canvas_size().width + 0.01,
                "{rect:?}"
            );
            at = run_frames(&mut app, at, 1);
        }
    }

    #[test]
    fn content_is_laid_out_at_the_target_size_while_growing() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        let _ = app.present(Event::Shortcut);
        run_frames(&mut app, Instant::now(), 3);
        assert!(app.size().height < 300.0);
        let content = app.content_rect();
        assert_eq!(content.size(), app.size_for(Shape::Expanded));
        assert_eq!(content.x, (app.canvas_size().width - content.width) / 2.0);
    }

    #[test]
    fn notch_reveal_waits_for_both_axes_and_restores_the_pill_during_collapse() {
        let expanded = Size::new(460.0, 252.0);
        let compact = Size::new(300.0, 40.0);
        assert_eq!(
            notch_reveal(Shape::Expanded, Size::new(240.0, 252.0), expanded),
            0.0
        );
        assert_eq!(notch_reveal(Shape::Expanded, expanded, expanded), 1.0);
        assert_eq!(notch_reveal(Shape::Compact, expanded, compact), 1.0);
    }

    #[test]
    fn first_frame_from_rest_is_a_real_frame_step() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        let start = Instant::now();
        let _ = app.present(Event::Shortcut);
        let _ = app.update(Message::Frame(start + Duration::from_micros(2_800)));
        let grown = app.size().height - 5.0;
        assert!(grown < 5.0, "first 360 Hz frame jumped {grown} px");
    }

    #[test]
    fn showing_the_notch_re_places_the_window() {
        let mut app = ready();
        let before = app.placements;
        let _ = app.present(Event::Shortcut);
        assert!(
            app.placements > before,
            "opening must re-place for display changes"
        );
    }

    #[test]
    fn opening_overshoots_inside_the_canvas_and_settles_exactly() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        app.config.notch_width = NotchWidth::L;
        let _ = app.present(Event::Shortcut);
        let target = app.size_for(Shape::Expanded);
        let (mut at, mut peak) = (Instant::now(), 0.0_f32);
        for _ in 0..120 {
            let _ = app.update(Message::Frame(at));
            at += Duration::from_micros(16_667);
            let size = app.size();
            assert!(size.width <= app.canvas_size().width);
            assert!(size.height <= app.canvas_size().height);
            peak = peak.max(app.spring.h.value);
        }
        assert!(peak > target.height + 1.0, "no bounce: {peak}");
        assert_eq!(app.size(), target);
        // Closing never bounces back out.
        let _ = app.present(Event::Shortcut);
        let closed = app.size_for(app.presence.shape());
        for _ in 0..120 {
            let _ = app.update(Message::Frame(at));
            at += Duration::from_micros(16_667);
            assert!(app.spring.h.value >= closed.height - 0.01);
        }
    }

    #[test]
    fn switching_slides_slides_the_tab_and_stops() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        let _ = app.present(Event::Shortcut);
        let _ = app.update(Message::Slides(slides::Action::OpenSlides));
        let at = run_frames(&mut app, Instant::now(), 120);
        assert!(!app.moving());
        let _ = app.update(Message::Slides(slides::Action::Show(2)));
        assert!(app.moving(), "the tab pill and slide animate");
        assert!(
            app.slides.shift.value > 0.0,
            "a later slide comes in from the right"
        );
        run_frames(&mut app, at, 60);
        assert!(!app.moving());
        assert_eq!(app.slides.tab.value, 200.0);
        assert_eq!(app.slides.shift.value, 0.0);
        // Reduce motion jumps.
        app.config.reduce_motion = ReduceMotion::On;
        let _ = app.update(Message::Slides(slides::Action::Show(0)));
        assert!(!app.moving());
        assert_eq!(app.slides.tab.value, 0.0);
    }

    /// A ready app with chat motion on, whatever this machine's animation setting is.
    fn moving_app() -> Island {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        app
    }

    /// Runs frames until nothing moves (at most 10 s of them); returns the time after.
    fn settle(app: &mut Island, from: Instant) -> Instant {
        let mut at = from;
        for _ in 0..600 {
            if !app.moving() {
                return at;
            }
            at = run_frames(app, at, 1);
        }
        panic!("the chat never settled: {:?}", app.fx);
    }

    #[test]
    fn the_send_button_springs_in_and_out_with_the_text() {
        let mut app = moving_app();
        assert!(!app.moving());
        assert_eq!(app.fx.send_look().scale, 0.0, "nothing to send: hidden");
        let _ = app.update(Message::Input("h".into()));
        assert!(app.moving(), "frames start");
        let t = run_frames(&mut app, Instant::now(), 2);
        let partway = app.fx.send_look();
        assert!(partway.scale > 0.0 && partway.scale != 1.0, "{partway:?}");
        let t = settle(&mut app, t);
        assert_eq!(app.fx.send_look(), appear::Look::REST);
        // More typing changes nothing.
        let _ = app.update(Message::Input("hi".into()));
        assert!(!app.moving());
        let _ = app.update(Message::Input("  ".into()));
        assert!(app.moving());
        settle(&mut app, t);
        assert_eq!(app.fx.send_look().scale, 0.0);
    }

    #[test]
    fn the_send_button_pops_into_stop_and_back() {
        let mut app = moving_app();
        let _ = app.update(Message::Input("hello".into()));
        let t = settle(&mut app, Instant::now());
        let _task = app.update(Message::Send);
        assert!(!app.fx.pop.settled(), "the icon pops into Stop");
        assert!(app.fx.send_look().scale < 1.0);
        let _ = app.chat_view();
        let t = settle(&mut app, t);
        assert_eq!(app.fx.send_look(), appear::Look::REST, "Stop stays shown");
        let id = app.request_id;
        let _ = app.update(Message::Finished(id, Ok(())));
        app.finish_reveal();
        assert!(app.moving(), "Stop leaves, nothing typed");
        settle(&mut app, t);
        assert_eq!(app.fx.send_look().scale, 0.0);
    }

    #[test]
    fn a_sent_bubble_rises_once_and_never_on_a_rebuild_or_a_chat_switch() {
        let mut app = moving_app();
        let window = app.window.unwrap();
        app.input = "hello".into();
        let _task = app.update(Message::Send);
        let chat = app.chat.id;
        let start = app.fx.bubble_look(chat, 0);
        assert_eq!(start.offset.y, chat_motion::BUBBLE_RISE);
        assert_eq!(start.alpha, 0.0);
        let (typed, _) = app
            .fx
            .ghost()
            .expect("the sent text lifts out of the field");
        assert_eq!(typed, "hello");
        assert!(app.input.is_empty());
        // Mid-rise, with the ghost and the waiting dots.
        let _ = app.chat_view();
        // Building the view doesn't step or restart anything.
        let _ = app.view(window);
        assert_eq!(app.fx.bubble_look(chat, 0), start);
        let t = settle(&mut app, Instant::now());
        assert_eq!(app.fx.bubble_look(chat, 0), appear::Look::REST);
        assert!(app.fx.ghost().is_none());
        // Rebuilds, ticks and a reply don't replay it.
        let _ = app.view(window);
        let _ = app.update(Message::Tick(t));
        let id = app.request_id;
        let _ = app.update(Message::Chunk(id, StreamEvent::Delta("hi".into())));
        assert_eq!(app.fx.bubble_look(chat, 0), appear::Look::REST);
        let _ = app.update(Message::Finished(id, Ok(())));
        app.finish_reveal();
        settle(&mut app, t);

        // Mid-rise, another chat opens: nothing carries over, even at the same index.
        exchange(&mut app, "second", "two");
        assert_ne!(app.fx.bubble_look(chat, 1), appear::Look::REST);
        let _ = app.update(Message::NewChat);
        assert!(app.fx.bubble.is_none() && app.fx.reply.is_none());
        app.input = "fresh".into();
        let _task = app.update(Message::Send);
        assert_eq!(
            app.fx.bubble_look(chat, 0),
            appear::Look::REST,
            "keyed to its own chat"
        );
        assert_ne!(app.fx.bubble_look(app.chat.id, 0), appear::Look::REST);
    }

    #[test]
    fn retry_keeps_the_bubble_still_and_the_reply_rises_again() {
        let mut app = moving_app();
        exchange(&mut app, "hello", "bad");
        let t = settle(&mut app, Instant::now());
        let _task = app.update(Message::Retry);
        let chat = app.chat.id;
        assert_eq!(app.fx.bubble_look(chat, 0), appear::Look::REST);
        assert!(app.fx.ghost().is_none(), "nothing was typed");
        let id = app.request_id;
        let _ = app.update(Message::Chunk(id, StreamEvent::Delta("better".into())));
        assert_ne!(app.fx.reply_look(chat, 0), appear::Look::REST);
        settle(&mut app, t);
    }

    #[test]
    fn the_reply_fades_up_once_when_its_first_text_shows() {
        let mut app = moving_app();
        app.input = "hello".into();
        let _task = app.update(Message::Send);
        let chat = app.chat.id;
        let id = app.request_id;
        assert_eq!(
            app.fx.reply_look(chat, 0),
            appear::Look::REST,
            "nothing yet"
        );
        let _ = app.update(Message::Chunk(id, StreamEvent::Delta("Hi".into())));
        let _ = app.chat_view();
        let start = app.fx.reply_look(chat, 0);
        assert_eq!(start.offset.y, chat_motion::REPLY_RISE);
        assert_eq!(start.alpha, 0.0);
        let t = run_frames(&mut app, Instant::now(), 3);
        let partway = app.fx.reply_look(chat, 0);
        // More text doesn't restart it.
        let _ = app.update(Message::Chunk(id, StreamEvent::Delta(" there".into())));
        assert_eq!(app.fx.reply_look(chat, 0), partway);
        assert!(partway.alpha > 0.0 && partway.offset.y < chat_motion::REPLY_RISE);
        settle(&mut app, t);
        assert_eq!(app.fx.reply_look(chat, 0), appear::Look::REST);
    }

    #[test]
    fn waiting_dots_need_no_frames_of_their_own() {
        let mut app = moving_app();
        app.input = "hello".into();
        let _task = app.update(Message::Send);
        settle(&mut app, Instant::now());
        // Still waiting for the first word: the dots ride the mascot's ticks, no frames.
        assert!(app.request.is_some() && app.shown_last().is_empty());
        assert!(!app.moving());
        assert!(app.mood().animated(), "the 33 ms tick runs while thinking");
        let _ = app.chat_view();
        // Without the mascot the dots still get their ticks.
        app.config.mascot = false;
        assert!(app.mood().animated());
        let _ = app.chat_view();
    }

    #[test]
    fn an_error_or_a_stop_shakes_the_reply_and_quitting_does_not() {
        let mut app = moving_app();
        app.input = "hello".into();
        let _task = app.update(Message::Send);
        let t = settle(&mut app, Instant::now());
        let id = app.request_id;
        let _ = app.update(Message::Finished(id, Err("boom".into())));
        let chat = app.chat.id;
        assert!(app.fx.shake.is_some());
        let t = run_frames(&mut app, t, 3);
        assert!(app.fx.shake_look(chat, 0).offset.x.abs() > 0.5);
        let _ = app.chat_view();
        let t = settle(&mut app, t);
        assert_eq!(app.fx.shake_look(chat, 0), appear::Look::REST);

        app.input = "again".into();
        let _task = app.update(Message::Send);
        let t = settle(&mut app, t);
        let _ = app.update(Message::Cancel);
        assert!(app.fx.shake.is_some(), "a stop shakes");
        let t = settle(&mut app, t);
        // Cancel with nothing running doesn't.
        let _ = app.update(Message::Cancel);
        assert!(app.fx.shake.is_none());

        app.input = "last".into();
        let _task = app.update(Message::Send);
        settle(&mut app, t);
        let _ = app.update(Message::Quit);
        assert!(app.fx.shake.is_none(), "quitting isn't a failure");
    }

    #[test]
    fn a_copy_shows_its_check_for_a_moment() {
        let mut app = moving_app();
        exchange(&mut app, "hello", "the answer");
        let t = settle(&mut app, Instant::now());
        let _task = app.update(Message::CopyCode("the answer".into()));
        assert_eq!(app.copied.as_deref(), Some("the answer"));
        assert_eq!(
            app.fx.copy_look("the answer").alpha,
            0.0,
            "the check pops in"
        );
        let _ = app.chat_view();
        let first = app.copy_generation;
        let t = settle(&mut app, t);
        // Copied again before the first timer: only the newest timer clears it.
        let _task = app.update(Message::CopyCode("the answer".into()));
        assert!(!app.moving(), "same button, no second pop");
        let _ = app.update(Message::CopyExpired(first));
        assert_eq!(app.copied.as_deref(), Some("the answer"), "stale timer");
        let _ = app.update(Message::CopyExpired(app.copy_generation));
        assert_eq!(app.copied, None, "expired");
        assert!(app.moving(), "the copy icon pops back");
        settle(&mut app, t);
        assert_eq!(app.fx.copy_look("the answer"), appear::Look::REST);
        assert_eq!(COPIED_FOR, Duration::from_millis(1200));
    }

    #[test]
    fn reduce_motion_snaps_every_chat_effect() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::On;
        let _ = app.update(Message::Input("hello".into()));
        assert!(!app.moving());
        assert_eq!(app.fx.send_look(), appear::Look::REST, "shown at once");
        let _task = app.update(Message::Send);
        assert!(!app.moving());
        let chat = app.chat.id;
        assert_eq!(app.fx.bubble_look(chat, 0), appear::Look::REST);
        assert!(app.fx.ghost().is_none());
        let id = app.request_id;
        let _ = app.update(Message::Chunk(id, StreamEvent::Delta("Hi".into())));
        assert_eq!(app.fx.reply_look(chat, 0), appear::Look::REST);
        let _ = app.update(Message::Cancel);
        assert_eq!(app.fx.shake_look(chat, 0), appear::Look::REST);
        let _task = app.update(Message::CopyCode("Hi".into()));
        assert_eq!(app.fx.copy_look("Hi"), appear::Look::REST);
        assert!(!app.moving());
        let _ = app.chat_view();
    }

    #[test]
    fn reduce_motion_snaps() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::On;
        let _ = app.present(Event::Shortcut);
        assert_eq!(app.size(), app.size_for(Shape::Expanded));
        assert!(!app.animating());
    }

    #[test]
    fn no_frames_when_settled() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        assert!(!app.animating());
        let _ = app.present(Event::Shortcut);
        run_frames(&mut app, Instant::now(), 120);
        assert!(!app.animating());
        assert_eq!(app.size(), app.size_for(Shape::Expanded));
    }

    /// Frames 1/60 s apart until the theme stops crossfading; returns how many it took.
    fn frames_until_theme_settles(app: &mut Island) -> (u32, Vec<f32>) {
        let mut at = Instant::now();
        let mut seen = Vec::new();
        for frame in 0..120 {
            if !app.moving() {
                return (frame, seen);
            }
            let _ = app.update(Message::Frame(at));
            seen.push(app.theme_blend());
            at += Duration::from_micros(16_667);
        }
        panic!("the theme never settled");
    }

    #[test]
    fn theme_switch_crossfades_and_settles() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        app.config.theme = ThemeChoice::Dark;
        app.theme_mix = Spring::new(0.0);
        let accent = app.config.accent;
        assert!(!app.moving(), "nothing ticks at rest");
        assert_eq!(app.tokens(), Tokens::with_accent(false, accent));

        let _ = app.update(Message::Theme);
        assert_eq!(app.config.theme, ThemeChoice::Light);
        assert!(app.moving(), "the switch asks for frames");
        // Nothing has been drawn yet: still dark until the first frame.
        assert!(!app.light());
        assert_eq!(app.tokens(), Tokens::with_accent(false, accent));

        let (frames, seen) = frames_until_theme_settles(&mut app);
        // About 0.2 to 0.5 s at 60 Hz, blending through the colours in between.
        assert!((12..=30).contains(&frames), "settled after {frames} frames");
        let near = seen.iter().position(|b| *b >= 0.95).unwrap() + 1;
        assert!((13..=19).contains(&near), "95 % after {near} frames");
        assert!(seen.windows(2).all(|w| w[1] >= w[0]), "{seen:?}");
        let mid = seen.iter().copied().find(|b| *b > 0.3 && *b < 0.7);
        assert!(mid.is_some(), "a frame lands mid-blend: {seen:?}");
        // The toggle's glyph dips halfway, where the sun and moon swap.
        app.theme_mix = Spring::new(50.0);
        assert!(app.theme_pop() < 0.5);
        assert!(app.light());
        app.theme_mix = Spring::new(40.0);
        assert!(!app.light());
        let between = app.tokens();
        assert_ne!(between, Tokens::with_accent(false, accent));
        assert_ne!(between, Tokens::with_accent(true, accent));
        assert!(app.notch_fill().r > 0.0 && app.notch_fill().r < 1.0);
        app.theme_mix = Spring::new(100.0);

        // Settled on exactly the light theme, and nothing ticks.
        assert_eq!(app.theme_blend(), 1.0);
        assert!(app.light());
        assert_eq!(app.tokens(), Tokens::with_accent(true, accent));
        assert_eq!(app.notch_fill(), Tokens::new(true).background);
        assert_eq!(app.surface(), style::notch_surface(true));
        assert_eq!(app.raised(), style::notch_raised(true));
        assert_eq!(app.theme_pop(), 1.0);
        assert!(!app.moving());
        let _ = app.update(Message::Frame(Instant::now()));
        assert!(app.last_frame.is_none());

        // And back to dark.
        let _ = app.update(Message::Theme);
        assert_eq!(app.config.theme, ThemeChoice::Dark);
        assert!(app.moving());
        frames_until_theme_settles(&mut app);
        assert_eq!(app.tokens(), Tokens::with_accent(false, accent));
        assert_eq!(app.notch_fill(), iced::Color::from_rgb8(0, 0, 0));
        assert!(!app.moving());
    }

    #[test]
    fn theme_switch_can_reverse_mid_way() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        app.config.theme = ThemeChoice::Dark;
        app.theme_mix = Spring::new(0.0);
        let _ = app.update(Message::Theme);
        run_frames(&mut app, Instant::now(), 5);
        let part = app.theme_blend();
        assert!(part > 0.0 && part < 1.0);
        let _ = app.update(Message::Theme);
        assert_eq!(app.config.theme, ThemeChoice::Dark);
        frames_until_theme_settles(&mut app);
        assert_eq!(app.theme_blend(), 0.0);
    }

    #[test]
    fn reduce_motion_snaps_the_theme() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::On;
        app.config.theme = ThemeChoice::Dark;
        app.theme_mix = Spring::new(0.0);
        let _ = app.update(Message::Theme);
        assert_eq!(app.theme_blend(), 1.0);
        assert_eq!(app.tokens(), Tokens::with_accent(true, app.config.accent));
        assert!(!app.moving(), "no frames for a snapped switch");
    }

    #[test]
    fn following_windows_blends_its_switch() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        app.config.theme = ThemeChoice::System;
        app.system_light = false;
        app.theme_mix = Spring::new(0.0);
        // Windows turns light; the next message (here a blink check) picks it up.
        app.system_light = true;
        let _ = app.update(Message::Blink(Instant::now()));
        assert!(app.moving());
        assert_eq!(app.theme_blend(), 0.0);
        let (frames, _) = frames_until_theme_settles(&mut app);
        assert!(frames > 5, "blended, not snapped");
        assert!(app.light());
        assert!(!app.moving());
    }

    #[test]
    fn the_saved_theme_loads_without_a_crossfade() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        app.theme_mix = Spring::new(0.0);
        let config = Config {
            theme: ThemeChoice::Light,
            reduce_motion: ReduceMotion::Off,
            ..Config::default()
        };
        let _ = app.update(loaded_msg(Ok(storage::Loaded {
            config,
            ..Default::default()
        })));
        assert_eq!(app.theme_blend(), 1.0);
        assert!(!app.moving());
    }

    #[test]
    fn notch_rect_follows_position() {
        let mut app = ready();
        let canvas = app.canvas_size();
        let width = app.size().width;
        app.config.notch_position = NotchPosition::Centre;
        assert_eq!(app.notch_rect().x, (canvas.width - width) / 2.0);
        app.config.notch_position = NotchPosition::Left;
        assert_eq!(app.notch_rect().x, 0.0);
        app.config.notch_position = NotchPosition::Right;
        assert_eq!(app.notch_rect().x, canvas.width - width);
        assert_eq!(app.notch_rect().y, 0.0);
        assert_eq!(
            canvas,
            Size::new(600.0 + OVERSHOOT_ROOM, 580.0 + OVERSHOOT_ROOM)
        );
    }

    #[test]
    fn the_hovered_pill_swells_and_settles_back_when_the_pointer_leaves() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        let compact = app.size_for(Shape::Compact);
        let swollen = Size::new(
            compact.width + HOVER_SWELL.width,
            compact.height + HOVER_SWELL.height,
        );
        hover(&mut app);
        let target = Size::new(app.spring.w.target, app.spring.h.target);
        assert_eq!(target, swollen);
        let at = run_frames(&mut app, Instant::now(), 120);
        assert!(!app.animating(), "nothing ticks once swollen");
        assert_eq!(app.size(), swollen);
        let region = app.region;
        // All of the swollen pill takes the click.
        assert_eq!(app.content_rect().size(), swollen);

        // Leaving: the pill is still Hover for a moment, but shrinks back at once.
        let _ = app.present_at(Event::CursorLeft, at);
        assert_eq!(app.presence.state(), State::Hover);
        let target = Size::new(app.spring.w.target, app.spring.h.target);
        assert_eq!(target, compact);
        assert!(app.animating());
        run_frames(&mut app, at, 120);
        assert!(!app.animating());
        assert_eq!(app.size(), compact);
        assert_ne!(app.region, region, "the window region was re-cut");

        // Coming back during the grace period swells it again.
        let _ = app.present(Event::CursorEntered);
        assert_eq!(app.spring.w.target, swollen.width);
    }

    #[test]
    fn the_pills_words_stay_put_as_it_swells_at_every_position() {
        for position in [
            NotchPosition::Centre,
            NotchPosition::Left,
            NotchPosition::Right,
        ] {
            let mut app = ready();
            app.config.notch_position = position;
            hover(&mut app);
            assert_ne!(app.swell(), (0.0, 0.0));
            // Where the content sits in the unswollen pill...
            let compact = app.size_for(Shape::Compact).width;
            let x = app.x_in_canvas(compact);
            // ...is where the swollen pill's padding puts it.
            let (left, right, _) = app.swell_padding();
            let rect = app.content_rect();
            assert_eq!(
                (rect.x + left, rect.x + rect.width - right),
                (x, x + compact),
                "{position:?}"
            );
        }
    }

    #[test]
    fn the_swell_snaps_with_reduce_motion_and_skips_peeks() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::On;
        hover(&mut app);
        let compact = app.size_for(Shape::Compact);
        assert_eq!(app.size().width, compact.width + HOVER_SWELL.width);
        assert!(!app.animating());

        let mut app = ready();
        let _ = app.update(Message::PeekTest);
        let _ = app.present(Event::CursorEntered);
        assert_eq!(app.presence.state(), State::Peek);
        assert_eq!(app.spring.w.target, compact.width, "a peek doesn't swell");
    }

    #[test]
    fn peek_message_shows_in_compact() {
        let mut app = ready();
        let _ = app.update(Message::PeekTest);
        assert_eq!(app.presence.state(), State::Peek);
        assert!(app.presence.message().is_some());
        let (w, h) = (app.spring.w.target, app.spring.h.target);
        assert_eq!(Size::new(w, h), app.size_for(Shape::Compact));
    }

    #[test]
    fn scrolling_up_stops_following_and_growth_alone_never_does() {
        let mut follow = Follow::default();
        // At the end of a 1000 px conversation in a 400 px view.
        follow.on_scroll(600.0, 400.0, 1000.0);
        assert!(follow.stick);
        // The reply grows under a still offset: keep following.
        follow.on_scroll(600.0, 400.0, 1400.0);
        assert!(follow.stick);
        // The user scrolls up to read: stop.
        follow.on_scroll(200.0, 400.0, 1400.0);
        assert!(!follow.stick);
        // More text arrives while they read: still stopped.
        follow.on_scroll(200.0, 400.0, 1800.0);
        assert!(!follow.stick);
        // Back down to within the slack of the end: follow again.
        follow.on_scroll(1390.0, 400.0, 1800.0);
        assert!(follow.stick);
    }

    #[test]
    fn chunks_leave_a_reader_alone_until_the_next_prompt() {
        let mut app = ready();
        app.input = "first".into();
        let _ = app.update(Message::Send);
        let id = app.request_id;
        app.follow.on_scroll(600.0, 400.0, 1000.0);
        app.follow.on_scroll(100.0, 400.0, 1000.0);
        let _ = app.update(Message::Chunk(id, StreamEvent::Delta("more".into())));
        let _ = app.update(Message::Finished(id, Ok(())));
        assert!(!app.follow.stick, "a streamed reply pulled the reader down");
        app.finish_reveal();
        app.input = "second".into();
        let _ = app.update(Message::Send);
        assert_eq!(app.follow, Follow::default());
    }

    #[test]
    fn panel_fits_short_work_areas() {
        let full = 580.0;
        assert_eq!(panel_height(full, None), full);
        assert_eq!(canvas_height(full, None), full);
        // Plenty of room, or exactly the gap to spare.
        for work in [1032.0, full + PANEL_GAP] {
            assert_eq!(panel_height(full, Some(work)), full);
            assert_eq!(canvas_height(full, Some(work)), full);
        }
        // 1366 x 768 at 125 % with a 40 px taskbar: 582 px tall, so 6 px under the gap.
        assert_eq!(panel_height(full, Some(582.0)), 574.0);
        assert_eq!(canvas_height(full, Some(582.0)), 580.0);
        // 1920 x 1080 at 200 % with a 48 px taskbar: 516 px.
        assert_eq!(panel_height(full, Some(516.0)), 508.0);
        assert_eq!(canvas_height(full, Some(516.0)), 516.0);
        // Short enough that the gap would leave less than the floor: the gap goes first.
        assert_eq!(panel_height(full, Some(264.0)), MIN_PANEL_HEIGHT);
        // Below the floor the work area still wins: the native window stops there.
        assert_eq!(panel_height(full, Some(240.0)), 240.0);
        assert_eq!(canvas_height(full, Some(240.0)), 240.0);
        assert_eq!(panel_height(slides::HEIGHT, Some(254.0)), slides::HEIGHT);
        assert_eq!(panel_height(slides::HEIGHT, Some(240.0)), 240.0);
        for work in [
            0.0, 100.0, 200.0, 240.0, 259.0, 260.0, 267.0, 268.0, 300.0, 587.0, 588.0, 600.0,
            5000.0,
        ] {
            let (panel, canvas) = (
                panel_height(full, Some(work)),
                canvas_height(full, Some(work)),
            );
            assert!(
                panel <= canvas && canvas <= work && canvas <= full,
                "{work}"
            );
        }
    }

    #[test]
    fn subpixel_scroll_steps_add_up_to_a_move() {
        let mut follow = Follow::default();
        follow.on_scroll(600.0, 400.0, 1000.0);
        assert!(follow.stick);
        // A touchpad creeping up 0.4 px at a time, 100 times: 40 px up, past the slack.
        let mut offset = 600.0;
        for _ in 0..100 {
            offset -= 0.4;
            follow.on_scroll(offset, 400.0, 1000.0);
        }
        assert!(!follow.stick, "40 px up still followed");
    }

    #[test]
    fn a_short_work_area_shrinks_the_open_panel_and_recuts_the_region() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::On;
        let _ = app.present(Event::Shortcut);
        assert_eq!(app.size().height, 580.0);
        let now = app.placements;
        let cuts = app.region_cuts;
        let _ = app.update(Message::WorkArea(now, Some(516.0)));
        assert_eq!(app.size_for(Shape::Expanded).height, 508.0);
        assert_eq!(app.size().height, 508.0);
        assert_eq!(app.canvas_size().height, 516.0);
        assert!(app.region_cuts > cuts);
        assert_eq!(app.region.map(|(_, h, _)| h), Some(508));
        // The same report again changes nothing.
        let cuts = app.region_cuts;
        let _ = app.update(Message::WorkArea(now, Some(516.0)));
        assert_eq!(app.region_cuts, cuts);
        // A taller monitor gives the full panel back.
        let _ = app.update(Message::WorkArea(now, Some(1400.0)));
        assert_eq!(app.size().height, 580.0);
        assert_eq!(app.canvas_size().height, 580.0 + OVERSHOOT_ROOM);
    }

    #[test]
    fn below_the_floor_window_canvas_and_region_agree() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::On;
        let _ = app.present(Event::Shortcut);
        let _ = app.update(Message::WorkArea(app.placements, Some(240.0)));
        assert_eq!(app.canvas_size().height, 240.0);
        assert_eq!(app.size().height, 240.0);
        assert_eq!(app.region.map(|(_, h, _)| h), Some(240));
    }

    #[test]
    fn stale_or_failed_placements_keep_the_confirmed_height() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::On;
        let _ = app.present(Event::Shortcut);
        let first = app.placements;
        let _ = app.update(Message::Toggle);
        let _ = app.update(Message::Toggle);
        let latest = app.placements;
        assert!(latest > first, "reopening re-places");
        // The newer placement, on a tall monitor, answers first.
        let _ = app.update(Message::WorkArea(latest, Some(1400.0)));
        assert_eq!(app.work_height, Some(1400.0));
        // The older one, from a short monitor, arrives late: dropped.
        let _ = app.update(Message::WorkArea(first, Some(516.0)));
        assert_eq!(app.work_height, Some(1400.0));
        assert_eq!(app.size().height, 580.0);
        // A placement that failed reports nothing: the last cap stays.
        let _ = app.update(Message::WorkArea(latest, Some(516.0)));
        let _ = app.update(Message::WorkArea(latest, None));
        assert_eq!(app.work_height, Some(516.0));
        assert_eq!(app.size().height, 508.0);
    }

    #[test]
    fn the_settling_frame_cuts_the_exact_final_region() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        let _ = app.present(Event::Shortcut);
        app.spring.snap();
        // A fraction short of the target, still moving: rounds to the final whole pixels.
        app.spring.h.value -= 0.4;
        app.spring.h.velocity = 12.0;
        assert!(app.animating());
        let _ = app.update_region();
        assert_eq!(app.region.map(|(_, h, _)| h), Some(580));
        let mut at = Instant::now();
        let mut cut_at_settle = false;
        for _ in 0..60 {
            let cuts = app.region_cuts;
            at = run_frames(&mut app, at, 1);
            if !app.animating() {
                cut_at_settle = app.region_cuts > cuts;
                break;
            }
        }
        assert!(!app.animating());
        assert!(
            cut_at_settle,
            "the final frame kept a region cut short of the notch"
        );
        // Settled: later frames cut nothing.
        let cuts = app.region_cuts;
        run_frames(&mut app, at, 5);
        assert_eq!(app.region_cuts, cuts);
    }

    #[test]
    fn fit_line_cuts_on_characters_and_marks_the_cut() {
        assert_eq!(fit_line("Ask anything", 20), "Ask anything");
        assert_eq!(fit_line("Ask anything", 12), "Ask anything");
        assert_eq!(fit_line("Ask anything", 8), "Ask any…");
        assert_eq!(fit_line("Ask anything", 5), "Ask…");
        assert_eq!(fit_line("Ask anything", 1), "…");
        assert_eq!(fit_line("Ask anything", 0), "…");
        assert_eq!(fit_line("", 0), "");
        assert_eq!(fit_line("one\ntwo", 20), "one…");
        assert_eq!(fit_line("更新已准备好请点击重新启动", 6), "更新已准备…");
        assert_eq!(fit_line("👋🏽 hello", 3), "👋🏽…");
        assert_eq!(fit_line("e\u{301}e\u{301}e\u{301}", 4), "e\u{301}e…");
    }

    #[test]
    fn pill_statuses_fit_on_one_line() {
        for width in NotchWidth::ALL {
            let pill = width.compact().0;
            for status in [
                "Thinking…",
                "Replying…",
                "All done",
                "Napping",
                "Listening…",
                "Ask anything",
                "Update 10.10.10 ready",
            ] {
                assert!(
                    status.chars().count() <= pill_chars(pill, true),
                    "{status} {width:?}"
                );
            }
        }
        // The update peek fits whole in the default and wide pills.
        let peek = "Update 0.6.1 ready — click to restart";
        for width in [NotchWidth::M, NotchWidth::L] {
            let chars = pill_chars(width.compact().0, false);
            assert_eq!(fit_line(peek, chars), peek, "{width:?}");
        }
        // The narrow one cuts it on one line, never wraps it.
        let cut = fit_line(peek, pill_chars(NotchWidth::S.compact().0, false));
        assert!(cut.ends_with('…') && !cut.contains('\n'), "{cut}");
    }

    #[test]
    fn up_and_down_recall_this_chats_prompts() {
        let mut app = ready();
        let _ = app.update(Message::Toggle);
        let id = app.window.unwrap();
        for prompt in ["first", "second"] {
            app.turns.push(Turn {
                user: prompt.into(),
                assistant: "ok".into(),
                complete: true,
            });
        }
        let _ = app.update(Message::Recall(id, true));
        assert_eq!(app.input, "second");
        let _ = app.update(Message::Recall(id, true));
        assert_eq!(app.input, "first");
        // The oldest prompt stays put.
        let _ = app.update(Message::Recall(id, true));
        assert_eq!(app.input, "first");
        let _ = app.update(Message::Recall(id, false));
        assert_eq!(app.input, "second");
        let _ = app.update(Message::Recall(id, false));
        assert_eq!(app.input, "");
        // Down on an empty prompt and Up on a typed one do nothing.
        let _ = app.update(Message::Recall(id, false));
        assert_eq!(app.input, "");
        let _ = app.update(Message::Input("draft".into()));
        let _ = app.update(Message::Recall(id, true));
        assert_eq!(app.input, "draft");
    }

    #[test]
    fn ctrl_n_starts_a_new_chat_only_in_the_open_notch() {
        let mut app = ready();
        let notch = app.window.unwrap();
        app.turns.push(Turn {
            user: "hi".into(),
            assistant: "ok".into(),
            complete: true,
        });
        // Closed notch: nothing happens.
        let _ = app.update(Message::NewChatKey(notch));
        assert_eq!(app.turns.len(), 1);
        let _ = app.update(Message::Toggle);
        // Another window (the app window): nothing happens.
        let _ = app.update(Message::NewChatKey(window::Id::unique()));
        assert_eq!(app.turns.len(), 1);
        let _ = app.update(Message::NewChatKey(notch));
        assert!(app.turns.is_empty());
    }

    #[test]
    fn dressing_bloop_applies_at_once_and_poking_makes_it_giggle() {
        let mut app = ready();
        let look = Look {
            hat: bloop::config::Hat::TopHat,
            ..Look::default()
        };
        let _ = app.update(Message::SetLook(look));
        assert_eq!(app.config.look, look);
        assert_eq!(app.draft_config.look, look);
        let _ = app.update(Message::ShuffleLook);
        assert_ne!(app.config.look, look);
        let _ = app.update(Message::PokeMascot);
        assert_eq!(app.mood(), Mood::Laughing);
    }

    #[test]
    fn send_marks_presence_busy() {
        let mut app = ready();
        let _ = app.update(Message::Toggle);
        assert_eq!(app.presence.state(), State::Open);
        app.input = "hello".into();
        let _task = app.update(Message::Send);
        let _ = app.update(Message::Focus(app.window.unwrap(), false));
        assert_eq!(app.presence.state(), State::Peek);
        let id = app.request_id;
        let _ = app.update(Message::Finished(id, Ok(())));
        assert_eq!(app.presence.message(), Some("All done"));
    }

    #[test]
    fn cancelled_reply_does_not_pin_the_pill() {
        let mut app = ready();
        let _ = app.update(Message::Toggle);
        app.input = "hello".into();
        let _task = app.update(Message::Send);
        let _ = app.cancel();
        let _ = app.update(Message::Focus(app.window.unwrap(), false));
        assert_eq!(app.presence.state(), State::Sliver);
    }

    #[test]
    fn cancel_updates_the_hit_region_when_reduced_motion_collapses_the_peek() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::On;
        let _ = app.update(Message::Toggle);
        app.input = "hello".into();
        let _ = app.update(Message::Send);
        let _ = app.update(Message::Focus(app.window.unwrap(), false));
        assert_eq!(app.presence.state(), State::Peek);

        let task = app.update(Message::Cancel);
        assert_eq!(app.presence.state(), State::Sliver);
        assert!(task.units() > 0, "native hit region must be updated");
    }

    #[test]
    fn hover_perks_mascot() {
        let mut app = ready();
        let _ = app.update(Message::Cursor(app.window.unwrap(), true));
        let _ = app.update(Message::Deadline(
            Instant::now() + Duration::from_millis(200),
        ));
        assert_eq!(app.presence.state(), State::Hover);
        assert_eq!(app.mood(), Mood::Perk);
    }

    #[test]
    fn failed_save_keeps_application_open_on_quit() {
        let mut app = ready();
        app.quitting = true;
        app.saving = true;
        let _ = app.update(Message::JobDone(jobs::Done::SaveFailed {
            chat: None,
            error: "disk full".into(),
        }));
        assert!(!app.quitting);
        assert_eq!(app.presence.state(), State::Open);
        assert!(app.storage_warning.contains("disk full"));
    }

    #[test]
    fn streamed_reply_types_out_and_reacts_after() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        app.input = "tell me a joke".into();
        let _task = app.update(Message::Send);
        let id = app.request_id;
        assert_eq!(app.reply_mood(0).0, Mood::Thinking);
        let burst = "Why did the scarecrow win an award? He was outstanding in his field.";
        let _ = app.update(Message::Chunk(id, StreamEvent::Delta(burst.into())));
        // A burst does not land all at once: only the first few characters show.
        let first = app.shown(0).len();
        assert!(first > 0 && first < burst.len(), "{first}");
        assert_eq!(app.reply_mood(0).0, Mood::Talking);
        let _ = app.update(Message::Finished(id, Ok(())));
        // Still typing out, so no reaction yet.
        assert_eq!(app.mood(), Mood::Talking);
        let mut ticks = 0;
        while app.reveal.is_some() {
            let _ = app.update(Message::Tick(Instant::now()));
            ticks += 1;
            assert!(
                ticks < 60,
                "reveal should catch up within about two seconds"
            );
        }
        assert!(ticks > 3, "reveal should take a few frames, took {ticks}");
        assert_eq!(app.shown(0), burst);
        assert_eq!(app.mood(), Mood::Laughing);
        assert_eq!(app.reply_mood(0).0, Mood::Laughing);
    }

    #[test]
    fn reduced_motion_shows_streamed_text_at_once() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::On;
        app.input = "hello".into();
        let _task = app.update(Message::Send);
        let id = app.request_id;
        let _ = app.update(Message::Chunk(
            id,
            StreamEvent::Delta("Hello there, friend.".into()),
        ));
        assert_eq!(app.shown(0), "Hello there, friend.");
        let _ = app.update(Message::Finished(id, Ok(())));
        assert_eq!(app.mood(), Mood::Happy);
    }

    #[test]
    fn failed_or_stopped_reply_makes_bloop_mad_and_older_replies_sleep() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        app.input = "hello".into();
        let _task = app.update(Message::Send);
        let id = app.request_id;
        let _ = app.update(Message::Chunk(
            id,
            StreamEvent::Delta("partial reply".into()),
        ));
        let _ = app.update(Message::Finished(id, Err("boom".into())));
        assert_eq!(app.shown(0), "partial reply");
        assert_eq!(app.mood(), Mood::Mad);
        app.input = "again".into();
        let _task = app.update(Message::Send);
        let _ = app.cancel();
        assert_eq!(app.reply_mood(0).0, Mood::Sleepy);
        assert_eq!(app.reply_mood(1).0, Mood::Mad);
        let _ = app.update(Message::Tick(Instant::now() + NAP_AFTER * 2));
        assert_eq!(app.reply_mood(1).0, Mood::Sleepy);
    }

    #[test]
    fn funny_replies_make_bloop_laugh() {
        assert_eq!(
            Mood::for_reply("hi", "Haha, nice one!", true),
            Mood::Laughing
        );
        assert_eq!(Mood::for_reply("hi", "That is 😂", true), Mood::Laughing);
        assert_eq!(
            Mood::for_reply("Tell me a joke", "Okay.", true),
            Mood::Laughing
        );
        assert_eq!(
            Mood::for_reply("fix punctuation", "Done.", true),
            Mood::Happy
        );
        assert_eq!(Mood::for_reply("hi", "A lollipop.", true), Mood::Happy);
        assert_eq!(Mood::for_reply("joke", "Haha", false), Mood::Mad);
    }

    #[test]
    fn mascot_reacts_to_reply_lifecycle() {
        let mut app = ready();
        assert_eq!(app.mood(), Mood::Idle);
        app.input = "hello".into();
        let _task = app.update(Message::Send);
        let id = app.request_id;
        assert_eq!(app.mood(), Mood::Thinking);
        let _ = app.update(Message::Chunk(id, StreamEvent::Delta("hi".into())));
        assert_eq!(app.mood(), Mood::Talking);
        let _ = app.update(Message::Finished(id, Ok(())));
        assert_eq!(app.mood(), Mood::Happy);
        let _ = app.update(Message::Tick(Instant::now() + Duration::from_secs(5)));
        assert_eq!(app.mood(), Mood::Idle);
        let _ = app.update(Message::Tick(Instant::now() + NAP_AFTER * 2));
        assert_eq!(app.mood(), Mood::Sleepy);
        let _ = app.update(Message::Toggle);
        assert_ne!(app.mood(), Mood::Sleepy);
    }

    #[test]
    fn mascot_clock_stops_when_collapsed_and_resumes_for_visible_or_pending_content() {
        let mut app = ready();
        assert!(!app.needs_mascot_clock());

        let _ = app.update(Message::Toggle);
        assert!(app.needs_mascot_clock());
        let _ = app.update(Message::Toggle);
        assert!(!app.needs_mascot_clock());

        let _ = app.update(Message::OpenWindow);
        assert!(app.needs_mascot_clock());
        let _ = app.update(Message::CloseRequested(app.app_window.unwrap()));
        assert!(!app.needs_mascot_clock());

        app.reveal = Some(0);
        assert!(app.needs_mascot_clock());
    }

    #[test]
    fn send_is_disabled_until_load_finishes() {
        let (mut app, _) = Island::new(Launch::Manual);
        app.input = "hello".into();
        let _ = app.update(Message::Send);
        assert!(app.turns.is_empty());
    }

    fn loaded(config: Config) -> Message {
        loaded_msg(Ok(storage::Loaded {
            config,
            ..Default::default()
        }))
    }

    #[test]
    fn damaged_history_notice_does_not_become_a_quit_warning() {
        let mut app = ready();
        let warning = "Could not open the newest saved conversation.";
        let _ = app.update(loaded_msg(Ok(storage::Loaded {
            warning: Some(warning.into()),
            ..Default::default()
        })));
        assert!(app.storage_warning.is_empty());
        assert_eq!(app.chats_notice, warning);

        let _ = app.update(Message::JobDone(jobs::Done::Saved(None)));
        assert_eq!(app.chats_notice, warning);
    }

    #[test]
    fn new_chat_keeps_the_old_one_in_the_list() {
        let mut app = ready();
        exchange(&mut app, "keep me", "saved");
        let old = app.chat.id;
        assert_eq!(app.chats[0].id, old);
        assert_eq!(app.chats[0].title, "keep me");
        let _ = app.update(Message::NewChat);
        assert!(app.turns.is_empty());
        assert_ne!(app.chat.id, old);
        assert_eq!(app.chats.len(), 1, "an empty chat isn't listed");
        exchange(&mut app, "second", "ok");
        assert_eq!(app.chats.len(), 2);
        assert_eq!(app.chats[0].id, app.chat.id, "newest first");
    }

    #[test]
    fn largest_saved_chat_id_does_not_block_creating_another_chat() {
        let mut app = ready();
        app.chat.id = i64::MAX;
        app.chats.push(app.chat.clone());
        let _ = app.update(Message::NewChat);
        assert!(app.chat.id > 0);
        assert_ne!(app.chat.id, i64::MAX);
    }

    fn with_cloud_profile(app: &mut Island) -> u32 {
        let id = app.config.next_profile_id().unwrap();
        app.config.profiles.push(bloop::config::Profile {
            id,
            name: "Cloud".into(),
            provider: Provider::OpenAi,
            endpoint: "https://api.example.com/v1".into(),
            model: "big".into(),
        });
        id
    }

    #[test]
    fn switching_profile_with_history_starts_a_new_chat() {
        let mut app = ready();
        let cloud = with_cloud_profile(&mut app);
        let _ = app.update(Message::PickProfile(cloud));
        assert_eq!(app.chat.profile, cloud, "an empty chat just switches");
        let _ = app.update(Message::PickProfile(0));
        exchange(&mut app, "local secret", "ok");
        assert_eq!(app.chat.destination, "local");
        let local_chat = app.chat.id;
        let _ = app.update(Message::PickProfile(cloud));
        assert_ne!(app.chat.id, local_chat);
        assert!(app.turns.is_empty());
        assert_eq!(app.chat.profile, cloud);
    }

    #[test]
    fn local_history_is_never_sent_to_a_changed_cloud_default() {
        let mut app = ready();
        exchange(&mut app, "local secret", "ok");
        app.config.provider = Provider::OpenAi;
        app.config.endpoint = "https://api.example.com/v1".into();
        app.input = "next".into();
        let _ = app.update(Message::Send);
        assert!(app.request.is_none());
        assert_eq!(app.turns.len(), 1);
        assert!(app.status.contains("api.example.com"), "{}", app.status);
        // Retry would resend the local prompt to the cloud too.
        let _ = app.update(Message::Retry);
        assert!(app.request.is_none());
        // A new chat may use it.
        let _ = app.update(Message::NewChat);
        app.input = "fresh".into();
        let _task = app.update(Message::Send);
        assert!(app.request.is_some());
        assert_eq!(app.chat.destination, "cloud:https://api.example.com");
    }

    #[test]
    fn deleted_profile_blocks_sending_until_a_new_chat() {
        let mut app = ready();
        let cloud = with_cloud_profile(&mut app);
        let _ = app.update(Message::PickProfile(cloud));
        app.config.profiles.clear();
        app.input = "hi".into();
        let _ = app.update(Message::Send);
        assert!(app.request.is_none());
        assert!(app.status.contains("deleted"));
        let _ = app.update(Message::NewChat);
        assert_eq!(app.chat.profile, 0);
    }

    #[test]
    fn clipboard_text_goes_with_the_next_prompt_once() {
        let mut app = ready();
        let _ = app.update(Message::Clipboard(app.chat.id, Some("   ".into())));
        assert!(app.attachment.is_none());
        assert!(!app.status.is_empty());
        let _ = app.update(Message::Clipboard(
            app.chat.id,
            Some("Error 0x80070005".into()),
        ));
        assert!(app.attachment.is_some());
        let _task = app.update(Message::Send);
        assert!(app.request.is_some(), "an attachment alone can be sent");
        assert!(app.turns[0].user.starts_with("Explain this."));
        assert!(app.turns[0].user.contains("Error 0x80070005"));
        assert!(app.attachment.is_none());
        assert_eq!(app.chat.title, "Explain this.");
    }

    #[test]
    fn too_long_question_with_clipboard_is_refused() {
        let mut app = ready();
        let _ = app.update(Message::Clipboard(app.chat.id, Some("x".repeat(6000))));
        app.input = "q".repeat(3000);
        let _ = app.update(Message::Send);
        assert!(app.request.is_none());
        assert!(
            app.attachment.is_some(),
            "kept so the user can shorten the question"
        );
    }

    fn turns(user: &str) -> Vec<Turn> {
        vec![Turn {
            user: user.into(),
            assistant: "ok".into(),
            complete: true,
        }]
    }

    #[test]
    fn switching_chats_keeps_the_outgoing_chats_save_in_order() {
        let mut app = ready();
        app.storage_disabled = false;
        app.db_path = Some(PathBuf::from("unused.sqlite3"));
        app.saving = true; // a save is running
        exchange(&mut app, "chat A", "final reply");
        let a = app.chat.id;
        let _ = app.update(Message::NewChat);
        let _ = app.update(Message::Chat(ChatAction::Open(42)));
        // A's finished turns are queued, and the load of chat 42 comes after them.
        assert!(
            matches!(&app.jobs[0], jobs::Job::Save { chat: Some((c, t)), .. }
            if c.id == a && t[0].assistant == "final reply")
        );
        assert!(matches!(app.jobs.back(), Some(jobs::Job::Load(42))));
    }

    #[test]
    fn deleting_a_chat_waits_for_its_save_and_for_confirmation_from_storage() {
        let mut app = ready();
        app.storage_disabled = false;
        app.db_path = Some(PathBuf::from("unused.sqlite3"));
        app.saving = true;
        exchange(&mut app, "chat A", "reply");
        let a = app.chat.id;
        let _ = app.update(Message::Chat(ChatAction::Delete(a)));
        let _ = app.update(Message::Chat(ChatAction::DeleteConfirm));
        assert_eq!(app.chat.id, a);
        assert!(app.chats.iter().any(|c| c.id == a));
        assert!(app.jobs.iter().any(|job| matches!(job,
            jobs::Job::Save { chat: Some((c, _)), .. } if c.id == a)));
        assert!(matches!(app.jobs.back(), Some(jobs::Job::Delete(id)) if *id == a));
        let _ = app.update(Message::JobDone(jobs::Done::Deleted(a, Ok(()))));
        assert_ne!(app.chat.id, a);
        assert!(app.chats.iter().all(|c| c.id != a));
    }

    #[test]
    fn failed_delete_keeps_the_active_transcript() {
        let mut app = queued_storage();
        exchange(&mut app, "chat A", "latest reply");
        let a = app.chat.id;
        let _ = app.update(Message::Chat(ChatAction::Delete(a)));
        let _ = app.update(Message::Chat(ChatAction::DeleteConfirm));
        let _ = app.update(Message::Retry);
        assert!(app.request.is_none());

        let _ = app.update(Message::JobDone(jobs::Done::Deleted(
            a,
            Err("disk full".into()),
        )));
        assert_eq!(app.chat.id, a);
        assert_eq!(app.turns[0].assistant, "latest reply");
        assert!(app.chats.iter().any(|chat| chat.id == a));
        assert!(!app.deleting.contains(&a));
    }

    #[test]
    fn quit_waits_for_queued_jobs() {
        let mut app = ready();
        app.storage_disabled = false;
        app.db_path = Some(PathBuf::from("unused.sqlite3"));
        app.saving = true;
        let _ = app.update(Message::Quit);
        assert!(app.quitting);
        assert!(!app.jobs.is_empty(), "the final save waits its turn");
    }

    #[test]
    fn new_chat_and_late_clipboard_reads_drop_the_attachment() {
        let mut app = ready();
        let old = app.chat.id;
        let _ = app.update(Message::Clipboard(old, Some("private".into())));
        exchange(&mut app, "q", "a");
        let _ = app.update(Message::Clipboard(app.chat.id, Some("private".into())));
        let _ = app.update(Message::NewChat);
        assert!(app.attachment.is_none());
        let _ = app.update(Message::Clipboard(old, Some("late".into())));
        assert!(
            app.attachment.is_none(),
            "a read for another chat is ignored"
        );
    }

    #[test]
    fn chats_from_an_older_bloop_are_never_sent() {
        let mut app = ready();
        app.chat.destination = model::UNKNOWN_DESTINATION.into();
        app.turns = turns("old private prompt");
        app.sync_replies();
        app.input = "more".into();
        let _ = app.update(Message::Send);
        let _ = app.update(Message::Retry);
        assert!(app.request.is_none());
        assert!(app.status.contains("older bloop"));
    }

    #[test]
    fn a_pasted_key_never_follows_a_server_change() {
        let mut app = ready();
        app.draft_config.provider = Provider::OpenAi;
        app.draft_config.endpoint = "https://a.example.com/v1".into();
        let _ = app.update(Message::ApiKey("sk-a".into()));
        let _ = app.update(Message::Endpoint("https://a.example.com/v2".into()));
        assert_eq!(app.key_draft, "sk-a", "same server keeps it");
        let _ = app.update(Message::Endpoint("https://b.example.com/v1".into()));
        assert!(app.key_draft.is_empty());
        let _ = app.update(Message::ApiKey("sk-a".into()));
        let _ = app.update(Message::EditProfile(0));
        assert!(app.key_draft.is_empty());
    }

    #[test]
    fn a_pasted_key_never_follows_a_picked_server() {
        let mut app = ready();
        let _ = app.update(Message::PickChoice(Choice::ollama(
            "http://127.0.0.1:11434",
            "a",
        )));
        let _ = app.update(Message::ApiKey("sk-a".into()));
        let _ = app.update(Message::PickChoice(Choice::ollama(
            "http://127.0.0.1:8080",
            "b",
        )));
        assert!(app.key_draft.is_empty());
        let _ = app.update(Message::ApiKey("sk-a".into()));
        let _ = app.update(Message::NewProfile);
        assert!(app.key_draft.is_empty());
    }

    fn queued_storage() -> Island {
        let mut app = ready();
        app.storage_disabled = false;
        app.db_path = Some(PathBuf::from("unused.sqlite3"));
        app.saving = true; // a job is running
        app
    }

    fn other_chat(id: i64) -> (Chat, Vec<Turn>) {
        let chat = Chat {
            id,
            title: "Other".into(),
            ..Chat::default()
        };
        (chat, turns("other"))
    }

    #[test]
    fn chat_search_waits_for_the_latest_input_and_runs_one_scan_at_a_time() {
        let mut app = queued_storage();
        let search = |query: &str| Message::Chat(ChatAction::Search(query.into()));
        let ready = |id| Message::Chat(ChatAction::SearchReady(id));
        let results = |id| Message::Chat(ChatAction::Results(id, Ok(vec![])));

        let _ = app.update(search("m"));
        let first = app.search_id;
        let _ = app.update(search("ma"));
        let second = app.search_id;
        assert_eq!(app.search_running, None);
        assert_eq!(app.update(ready(first)).units(), 0);
        assert_eq!(app.update(ready(second)).units(), 1);
        assert_eq!(app.search_running, Some(second));

        let _ = app.update(search("march"));
        let latest = app.search_id;
        assert_eq!(app.update(ready(latest)).units(), 0);
        assert_eq!(app.search_running, Some(second));
        assert_eq!(app.update(results(second)).units(), 1);
        assert!(app.chat_hits.is_none());
        assert_eq!(app.search_running, Some(latest));
        let _ = app.update(results(latest));
        assert!(app.chat_hits.is_some());
        assert_eq!(app.search_running, None);
    }

    #[test]
    fn clearing_chat_search_discards_a_deferred_scan_and_its_previous_results() {
        let mut app = queued_storage();
        let _ = app.update(Message::Chat(ChatAction::Search("first".into())));
        let first = app.search_id;
        let _ = app.update(Message::Chat(ChatAction::SearchReady(first)));
        let _ = app.update(Message::Chat(ChatAction::Search("next".into())));
        let next = app.search_id;
        let _ = app.update(Message::Chat(ChatAction::SearchReady(next)));
        let _ = app.update(Message::Chat(ChatAction::Search(String::new())));
        let stale = Message::Chat(ChatAction::Results(first, Ok(vec![])));
        assert_eq!(app.update(stale).units(), 0);
        assert!(app.chat_hits.is_none());
        assert_eq!(app.search_running, None);
    }

    #[test]
    fn a_deleted_chat_is_never_opened() {
        let mut app = queued_storage();
        let _ = app.update(Message::Chat(ChatAction::Open(42)));
        let _ = app.update(Message::Chat(ChatAction::Delete(42)));
        let _ = app.update(Message::Chat(ChatAction::DeleteConfirm));
        assert!(
            app.jobs
                .iter()
                .all(|job| !matches!(job, jobs::Job::Load(42)))
        );
        // A read already under way lands after the delete was asked for.
        let _ = app.update(Message::JobDone(jobs::Done::Loaded(42, Ok(other_chat(42)))));
        assert_ne!(app.chat.id, 42);
    }

    #[test]
    fn a_late_chat_read_never_hides_a_new_reply() {
        let mut app = queued_storage();
        let _ = app.update(Message::Chat(ChatAction::Open(42)));
        exchange(&mut app, "here", "reply");
        let current = app.chat.id;
        let _ = app.update(Message::JobDone(jobs::Done::Loaded(42, Ok(other_chat(42)))));
        assert_eq!(app.chat.id, current);
        assert_eq!(app.turns[0].assistant, "reply");
    }

    #[test]
    fn opening_a_chat_shows_it_when_nothing_changed() {
        let mut app = queued_storage();
        let _ = app.update(Message::Chat(ChatAction::Open(42)));
        let _ = app.update(Message::JobDone(jobs::Done::Loaded(42, Ok(other_chat(42)))));
        assert_eq!(app.chat.id, 42);
        assert_eq!(app.turns[0].user, "other");
    }

    #[test]
    fn deleting_a_chat_keeps_queued_settings() {
        let mut app = queued_storage();
        exchange(&mut app, "chat A", "reply");
        let a = app.chat.id;
        app.config.ask_shortcut = "Ctrl+Alt+Q".into();
        let _ = app.persist();
        let _ = app.update(Message::Chat(ChatAction::Delete(a)));
        let _ = app.update(Message::Chat(ChatAction::DeleteConfirm));
        assert!(app.jobs.iter().any(|job| matches!(job,
            jobs::Job::Save { config, chat: Some((chat, _)) } if chat.id == a && config.ask_shortcut == "Ctrl+Alt+Q")));
    }

    #[test]
    fn exporting_another_chat_waits_for_its_saves() {
        let mut app = queued_storage();
        let _ = app.update(Message::Chat(ChatAction::Export(42)));
        assert!(matches!(app.jobs.back(), Some(jobs::Job::Export(42))));
    }

    #[test]
    fn failed_save_survives_switching_and_a_successful_unrelated_save() {
        let mut app = queued_storage();
        exchange(&mut app, "chat A", "unsaved reply");
        let a = app.chat.id;
        let snapshot = (app.chat.clone(), app.turns.clone());
        let _ = app.update(Message::NewChat);
        let _ = app.update(Message::Chat(ChatAction::Open(a)));

        let _ = app.update(Message::JobDone(jobs::Done::SaveFailed {
            chat: Some(snapshot),
            error: "disk full".into(),
        }));
        let _ = app.update(Message::JobDone(jobs::Done::Saved(None)));
        assert!(app.storage_warning.contains("disk full"));

        let _ = app.update(Message::JobDone(jobs::Done::Loaded(a, Ok(other_chat(a)))));
        assert_eq!(app.turns[0].assistant, "unsaved reply");
        let _ = app.update(Message::NewChat);
        app.saving = true;
        let _ = app.update(Message::Quit);
        assert!(
            app.jobs
                .iter()
                .any(|job| matches!(job, jobs::Job::Retry(id, _) if *id == a))
        );

        let _ = app.update(Message::JobDone(jobs::Done::Saved(Some(a))));
        assert!(!app.failed_saves.contains_key(&a));
        assert!(app.storage_warning.is_empty());
    }

    #[test]
    fn a_deferred_update_survives_a_reply() {
        let mut app = queued_storage();
        app.install_after_save = true;
        app.input = "hi".into();
        let _task = app.update(Message::Send);
        app.jobs.clear();
        let _ = app.update(Message::JobDone(jobs::Done::Saved(None)));
        assert!(app.install_after_save, "still waiting for the reply");
        let id = app.request_id;
        let _ = app.update(Message::Finished(id, Ok(())));
        assert!(
            !app.idle_storage(),
            "the save after the reply is under way and drains to the update"
        );
        let _ = app.update(Message::JobDone(jobs::Done::Saved(None)));
        assert!(!app.install_after_save, "the update was attempted");
    }

    #[test]
    fn oversized_settings_do_not_replace_the_live_config() {
        let mut app = ready();
        let original = app.config.endpoint.clone();
        app.draft_config.endpoint = format!("http://127.0.0.1:11434/{}", "x".repeat(32 * 1024));
        assert!(app.draft_config.validate().is_ok());
        let _ = app.update(Message::SaveSettings);
        assert_eq!(app.config.endpoint, original);
        assert!(app.status.contains("too large to save"));
    }

    #[test]
    fn custom_instructions_save_globally_and_trim() {
        let mut app = ready();
        let cloud = with_cloud_profile(&mut app);
        let _ = app.update(Message::Instructions(text_editor::Action::Edit(
            text_editor::Edit::Paste(std::sync::Arc::new("  I write Rust.\nBe brief.  ".into())),
        )));
        let _ = app.update(Message::EditProfile(cloud));
        assert!(app.config.instructions.is_empty(), "edits wait for Save");
        let _ = app.update(Message::SaveSettings);
        assert_eq!(app.config.instructions, "I write Rust.\nBe brief.");
        assert_eq!(
            app.config.with_profile(0).unwrap().instructions,
            app.config.with_profile(cloud).unwrap().instructions
        );
        assert_eq!(app.draft_config.instructions, app.config.instructions);
        assert_eq!(app.instructions_editor.text(), app.config.instructions);
        let _ = app.update(Message::Instructions(text_editor::Action::SelectAll));
        let _ = app.update(Message::Instructions(text_editor::Action::Edit(
            text_editor::Edit::Backspace,
        )));
        let _ = app.update(Message::SaveSettings);
        assert!(
            app.config.instructions.is_empty(),
            "instructions can be cleared"
        );
    }

    #[test]
    fn custom_instructions_over_limit_leave_saved_settings_alone() {
        let mut app = ready();
        let _ = app.update(Message::Instructions(text_editor::Action::Edit(
            text_editor::Edit::Paste(std::sync::Arc::new("é".repeat(1025))),
        )));
        let _ = app.update(Message::SaveSettings);
        assert!(app.config.instructions.is_empty());
        assert!(app.status.contains("2048 bytes"));
        assert_eq!(
            app.draft_config.instructions.len(),
            2050,
            "keep the draft for correction"
        );
    }

    #[test]
    fn custom_instructions_editor_loads_and_reopening_discards_unsaved_edits() {
        let mut app = ready();
        let config = Config {
            instructions: "I write Rust.\nBe brief.".into(),
            onboarded: true,
            ..Config::default()
        };
        let _ = app.update(loaded_msg(Ok(storage::Loaded {
            config,
            ..Default::default()
        })));
        assert_eq!(app.instructions_editor.text(), "I write Rust.\nBe brief.");
        let _ = app.update(Message::Instructions(text_editor::Action::SelectAll));
        let _ = app.update(Message::Instructions(text_editor::Action::Edit(
            text_editor::Edit::Insert('x'),
        )));
        assert_eq!(app.draft_config.instructions, "x");
        app.app_window = None;
        let _ = app.update(Message::OpenWindow);
        assert_eq!(app.instructions_editor.text(), "I write Rust.\nBe brief.");
        assert_eq!(app.draft_config.instructions, app.config.instructions);
    }

    #[test]
    fn a_deleted_profiles_id_is_never_reused() {
        let mut app = ready();
        let first = with_cloud_profile(&mut app);
        let _ = app.update(Message::EditProfile(first));
        let _ = app.update(Message::DeleteProfile(first));
        let _ = app.update(Message::DeleteProfileConfirm);
        assert!(app.config.profiles.is_empty());
        // A chat still pointing at the deleted id finds nothing, not a new profile.
        let _ = app.update(Message::NewProfile);
        let _ = app.update(Message::ProfileName("Later".into()));
        let _ = app.update(Message::SaveSettings);
        let later = app.config.profiles[0].id;
        assert_ne!(later, first);
        assert!(app.config.with_profile(first).is_none());
        // The counter survives a save and reload.
        let back: Config =
            serde_json::from_str(&serde_json::to_string(&app.config).unwrap()).unwrap();
        assert!(back.next_profile_id().unwrap() > later);
    }

    #[test]
    fn saving_a_new_profile_keeps_the_default_model() {
        let mut app = ready();
        let default_model = app.config.model.clone();
        let _ = app.update(Message::NewProfile);
        let _ = app.update(Message::ProfileName("Work".into()));
        let _ = app.update(Message::Model("other:1b".into()));
        let _ = app.update(Message::SaveSettings);
        assert_eq!(app.config.model, default_model);
        assert_eq!(app.config.profiles.len(), 1);
        assert_eq!(app.config.profiles[0].model, "other:1b");
        assert_eq!(
            app.profile_edit,
            ProfileEdit::Existing(app.config.profiles[0].id)
        );
        let _ = app.update(Message::EditProfile(0));
        assert_eq!(app.draft_config.model, default_model);
        let id = app.config.profiles[0].id;
        let _ = app.update(Message::EditProfile(id));
        let _ = app.update(Message::DeleteProfile(id));
        assert_eq!(app.config.profiles.len(), 1, "deleting waits for a yes");
        let _ = app.update(Message::DeleteProfileCancel);
        let _ = app.update(Message::DeleteProfileConfirm);
        assert_eq!(app.config.profiles.len(), 1, "Keep cancels it");
        let _ = app.update(Message::DeleteProfile(id));
        let _ = app.update(Message::DeleteProfileConfirm);
        assert!(app.config.profiles.is_empty());
        assert_eq!(app.profile_edit, ProfileEdit::Default);
    }

    #[test]
    fn the_starred_profile_starts_new_chats() {
        let mut app = ready();
        let cloud = with_cloud_profile(&mut app);
        app.draft_config.profiles = app.config.profiles.clone();
        let _ = app.update(Message::SetDefaultProfile(cloud));
        assert_eq!(app.config.default_profile, cloud);
        assert_eq!(app.draft_config.default_profile, cloud);
        exchange(&mut app, "hi", "ok");
        let _ = app.update(Message::NewChat);
        assert_eq!(app.chat.profile, cloud);

        // Saving other Model page edits keeps the star where it is.
        let _ = app.update(Message::EditProfile(0));
        let _ = app.update(Message::Model("other:1b".into()));
        let _ = app.update(Message::SaveSettings);
        assert_eq!(app.config.default_profile, cloud);
        assert_eq!(app.config.model, "other:1b");

        // Deleting the default hands the star back to the main profile.
        let _ = app.update(Message::DeleteProfile(cloud));
        let _ = app.update(Message::DeleteProfileConfirm);
        assert_eq!(app.config.default_profile, 0);
        assert!(app.config.validate().is_ok());
        let _ = app.update(Message::SetDefaultProfile(cloud));
        assert_eq!(
            app.config.default_profile, 0,
            "a missing profile can't be starred"
        );
    }

    #[test]
    fn deleting_the_chats_profile_never_strands_the_notch() {
        // An empty chat on the deleted profile moves to the default.
        let mut app = ready();
        let cloud = with_cloud_profile(&mut app);
        app.draft_config.profiles = app.config.profiles.clone();
        let _ = app.update(Message::PickProfile(cloud));
        assert_eq!(app.chat.profile, cloud);
        let _ = app.update(Message::DeleteProfile(cloud));
        let _ = app.update(Message::DeleteProfileConfirm);
        assert!(app.config.profiles.is_empty());
        assert_eq!(app.chat.profile, 0);
        assert!(app.config.with_profile(app.chat.profile).is_some());
        assert!(!app.can_start_new_chat(), "nothing to replace");

        // A chat with turns keeps its history, and New chat gets it going again.
        let mut app = ready();
        let cloud = with_cloud_profile(&mut app);
        app.draft_config.profiles = app.config.profiles.clone();
        let _ = app.update(Message::PickProfile(cloud));
        exchange(&mut app, "hi", "ok");
        let _ = app.update(Message::DeleteProfile(cloud));
        let _ = app.update(Message::DeleteProfileConfirm);
        assert_eq!(app.chat.profile, cloud);
        assert!(app.can_start_new_chat());
        let _ = app.update(Message::NewChat);
        assert_eq!(app.chat.profile, 0);
        assert!(app.turns.is_empty());
    }

    #[test]
    fn deleting_another_profile_keeps_the_one_being_edited() {
        let mut app = ready();
        let cloud = with_cloud_profile(&mut app);
        let other = app.config.next_profile_id().unwrap();
        app.config.profiles.push(bloop::config::Profile {
            id: other,
            name: "Other".into(),
            provider: Provider::Codex,
            endpoint: String::new(),
            model: String::new(),
        });
        let _ = app.update(Message::EditProfile(cloud));
        let _ = app.update(Message::DeleteProfile(other));
        let _ = app.update(Message::DeleteProfileConfirm);
        assert_eq!(app.profile_edit, ProfileEdit::Existing(cloud));
        assert_eq!(app.draft_config.model, "big");
    }

    fn first_launch() -> Island {
        let mut app = ready();
        // A real first launch has no notch yet; setup runs in the app window.
        app.window = None;
        let _ = app.update(loaded(Config::default()));
        app
    }

    #[test]
    fn first_launch_shows_onboarding_in_the_window() {
        let app = first_launch();
        assert!(app.onboarding.is_some());
        assert!(app.app_window.is_some());
        assert!(app.window.is_none());
    }

    #[test]
    fn finishing_opens_notch_and_home() {
        let mut app = first_launch();
        let _ = app.update(Message::ShowPage(AppPage::About));
        let _ = app.update(Message::OnboardSkip);
        assert!(app.config.onboarded);
        assert!(app.window.is_some());
        assert!(app.app_window.is_some());
        assert_eq!(app.page, AppPage::Home);
        assert_eq!(app.presence.message(), Some("I'm up here!"));
    }

    #[test]
    fn closing_mid_setup_opens_notch_and_keeps_setup_pending() {
        let mut app = first_launch();
        let id = app.app_window.unwrap();
        let _ = app.update(Message::CloseRequested(id));
        assert!(!app.config.onboarded);
        assert!(app.onboarding.is_none());
        assert!(app.window.is_some());
        assert!(app.app_window.is_none());
    }

    #[test]
    fn open_request_during_setup_keeps_the_step() {
        let mut app = first_launch();
        let _ = app.update(Message::OnboardNext);
        let step = app.onboarding.as_ref().unwrap().step();
        let window = app.app_window;
        let _ = app.update(Message::OpenWindow);
        assert_eq!(app.onboarding.as_ref().unwrap().step(), step);
        assert_eq!(app.app_window, window);
    }

    #[test]
    fn shortcut_during_setup_does_not_open_a_phantom_notch() {
        let mut app = first_launch();
        let id = app.app_window.unwrap();
        let _ = app.update(Message::Toggle);
        assert!(!app.is_open());
        let _ = app.update(Message::Platform(platform::Event::Toggle));
        assert!(!app.is_open());
        assert_eq!(app.app_window, Some(id));
        let _ = app.update(Message::Toggle);
        let _ = app.update(Message::Toggle);
        let _ = app.update(Message::CloseRequested(id));
        assert!(!app.is_open());
        assert!(app.window.is_some());
    }

    #[test]
    fn window_closed_clears_only_the_matching_app_window() {
        let mut app = ready();
        let _ = app.update(Message::OpenWindow);
        let id = app.app_window.unwrap();
        let _ = app.update(Message::WindowClosed(window::Id::unique()));
        assert_eq!(app.app_window, Some(id));
        let _ = app.update(Message::WindowClosed(id));
        assert!(app.app_window.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn closing_app_window_reclaims_heap_only_when_notch_is_idle() {
        let mut app = ready();
        let _ = app.update(Message::OpenWindow);
        let first = app.app_window.unwrap();
        let _ = app.update(Message::CloseRequested(first));
        assert_eq!(app.update(Message::WindowClosed(first)).units(), 1);

        let _ = app.update(Message::OpenWindow);
        let second = app.app_window.unwrap();
        let _ = app.update(Message::Toggle);
        assert_eq!(app.update(Message::WindowClosed(second)).units(), 0);
    }

    #[test]
    fn background_first_launch_still_onboards() {
        let mut app = Island::new(Launch::Background).0;
        let _ = app.update(loaded(Config::default()));
        assert!(app.onboarding.is_some());
        assert!(app.app_window.is_some());
    }

    #[test]
    fn onboarded_config_skips_setup() {
        let mut app = ready();
        let config = Config {
            onboarded: true,
            ..Config::default()
        };
        let _ = app.update(loaded(config));
        assert!(app.onboarding.is_none());
    }

    #[test]
    fn finishing_sets_onboarded_and_peeks() {
        let mut app = first_launch();
        for _ in 0..4 {
            let _ = app.update(Message::OnboardNext);
        }
        assert!(app.onboarding.as_ref().unwrap().is_last());
        let _ = app.update(Message::OnboardNext);
        assert!(app.onboarding.is_none());
        assert!(app.config.onboarded);
        assert_eq!(app.presence.state(), State::Peek);
        assert_eq!(app.presence.message(), Some("I'm up here!"));
    }

    #[test]
    fn skip_finishes_with_current_settings() {
        let mut app = first_launch();
        let _ = app.update(Message::OnboardSkip);
        assert!(app.onboarding.is_none());
        assert!(app.config.onboarded);
        assert_eq!(app.config.model, "qwen3:4b");
        assert_eq!(app.presence.state(), State::Peek);
    }

    #[test]
    fn invalid_draft_keeps_previous_config_on_finish() {
        let mut app = first_launch();
        let _ = app.update(Message::Endpoint("http://example.com".into()));
        let _ = app.update(Message::OnboardSkip);
        assert_eq!(app.config.endpoint, "http://127.0.0.1:11434");
        assert!(app.config.onboarded);
        assert!(app.onboarding.is_none());
    }

    fn found() -> Vec<Choice> {
        vec![
            Choice::ollama("http://127.0.0.1:11434", "llama3.2"),
            Choice::cli(Provider::ClaudeCode),
            Choice::cli(Provider::Codex),
        ]
    }

    #[test]
    fn detection_lists_every_found_provider() {
        let mut app = first_launch();
        let _ = app.update(Message::Detected(found()));
        assert_eq!(app.detection, Detection::Found(found()));
        // Current provider (Ollama) was found, so its first model is preselected.
        assert_eq!(app.draft_config.provider, Provider::Ollama);
        assert_eq!(app.draft_config.model, "llama3.2");
        let _ = app.update(Message::PickChoice(found()[2].clone()));
        assert_eq!(app.draft_config.provider, Provider::Codex);
        assert_eq!(app.draft_config.endpoint, "");
        assert_eq!(app.draft_config.model, "");
        let _ = app.update(Message::Detected(Vec::new()));
        assert_eq!(app.detection, Detection::NotFound);
    }

    #[test]
    fn late_detection_after_finish_is_ignored() {
        let mut app = first_launch();
        let _ = app.update(Message::OnboardSkip);
        let _ = app.update(Message::Detected(found()));
        assert_eq!(app.config.model, "qwen3:4b");
        assert_eq!(app.draft_config.model, "qwen3:4b");
        assert!(app.onboarding.is_none());
    }

    #[test]
    fn cli_provider_clears_endpoint_and_allows_blank_model() {
        let mut app = ready();
        let _ = app.update(Message::OpenWindow);
        let _ = app.update(Message::Provider(Provider::ClaudeCode));
        assert_eq!(app.draft_config.endpoint, "");
        let _ = app.update(Message::Model(String::new()));
        let _ = app.update(Message::SaveSettings);
        assert_eq!(app.status, "");
        assert_eq!(app.config.provider, Provider::ClaudeCode);
        assert!(app.config.model.is_empty());
    }

    #[test]
    fn icon_font_is_requested_once_the_first_window_opens() {
        let (mut app, _) = Island::new(Launch::Background);
        assert!(
            !app.icon_font_requested,
            "no window yet, so no renderer to load into"
        );
        let _ = app.update(loaded(Config {
            onboarded: true,
            ..Config::default()
        }));
        assert!(app.icon_font_requested);
        let _ = app.update(Message::OpenWindow);
        assert!(app.icon_font_requested);
    }

    #[test]
    fn header_uses_icons_once_the_font_loads() {
        let mut app = ready();
        assert!(!app.icons_ready);
        let _ = app.update(Message::FontLoaded(false));
        assert!(!app.icons_ready, "a failed font keeps the word labels");
        let _ = app.update(Message::FontLoaded(true));
        assert!(app.icons_ready);
    }

    #[test]
    fn dashboard_navigation() {
        let mut app = ready();
        let _ = app.update(Message::OpenWindow);
        assert_eq!(app.page, AppPage::Home);
        let _ = app.update(Message::ShowPage(AppPage::Appearance));
        assert_eq!(app.page, AppPage::Appearance);
        // Escape in the notch no longer walks back through settings pages.
        let _ = app.update(Message::Escape(app.window.unwrap()));
        assert_eq!(app.page, AppPage::Appearance);
    }

    #[test]
    fn notch_commands_run_locally_instead_of_sending() {
        let mut app = ready();
        let _ = app.update(Message::OpenClick);
        app.input = "remind me in 20 minutes to check the oven".into();
        let _ = app.update(Message::Send);
        assert!(
            app.request.is_none(),
            "a quick command never reaches the model"
        );
        assert!(app.input.is_empty());
        assert!(app.status.starts_with("Reminder set for"), "{}", app.status);
        app.input = "todo buy milk".into();
        let _ = app.update(Message::Send);
        assert_eq!(app.status, "Added to your to-dos");
        // Ordinary questions still go to the model.
        app.input = "remind me what a monad is".into();
        let _ = app.update(Message::Send);
        assert!(app.request.is_some());
    }

    #[test]
    fn due_reminders_peek_once_and_stale_timers_do_nothing() {
        use bloop::companion::{Data, Task as Todo};
        let mut app = ready();
        let due = model::unix_seconds() - 5;
        let _ = app.update(Message::Companion(companion::Action::Loaded(Ok(Data {
            tasks: vec![Todo {
                id: 1,
                text: "Stretch".into(),
                due: Some(due),
                done: false,
                fired: false,
            }],
            ..Data::default()
        }))));
        assert_eq!(app.presence.state(), State::Peek);
        assert_eq!(app.companion.notice, "Reminder: Stretch");
        // A timer from before the reminder fired is ignored.
        app.companion.notice.clear();
        let _ = app.update(Message::Companion(companion::Action::ReminderTimer(0)));
        assert!(app.companion.notice.is_empty());
    }

    #[test]
    fn focus_runs_and_can_stop() {
        let mut app = ready();
        let _ = app.update(Message::Companion(companion::Action::StartFocus(25 * 60)));
        assert!(app.companion.focus_until.is_some());
        assert_eq!(app.presence.state(), State::Peek);
        let _ = app.update(Message::Companion(companion::Action::StopFocus));
        assert!(app.companion.focus_until.is_none());
        for page in [AppPage::Today, AppPage::Tasks, AppPage::Notes] {
            let _ = app.update(Message::ShowPage(page));
            let _ = app.dashboard_view();
        }
    }

    #[test]
    fn dictation_hold_and_toggle_flows() {
        use dictation::{Action, Phase};
        let mut app = ready();
        let hotkey = |prompt, pressed| Message::Dictation(Action::Hotkey { prompt, pressed });
        // Hold to talk: release while listening starts transcribing and pins a peek.
        app.config.dictation_hold = true;
        app.dictation.phase = Phase::Listening;
        app.dictation.prompt = false;
        let _ = app.update(hotkey(true, false));
        assert_eq!(
            app.dictation.phase,
            Phase::Listening,
            "the other shortcut's release is ignored"
        );
        let _ = app.update(hotkey(false, false));
        assert_eq!(app.dictation.phase, Phase::Transcribing);
        assert_eq!(app.presence.state(), State::Peek);
        // Into the prompt: text lands in the input and the notch opens.
        app.dictation.prompt = true;
        app.input = "Hi".into();
        let _ = app.update(Message::Dictation(Action::Transcribed(Ok("there".into()))));
        assert_eq!(app.dictation.phase, Phase::Idle);
        assert_eq!(app.input, "Hi there");
        assert!(app.is_open());
        // Toggle: a release does nothing, the next press finishes.
        app.config.dictation_hold = false;
        app.dictation.phase = Phase::Listening;
        let _ = app.update(hotkey(true, false));
        assert_eq!(app.dictation.phase, Phase::Listening);
        let _ = app.update(hotkey(true, true));
        assert_eq!(app.dictation.phase, Phase::Transcribing);
        // A release that beat the microphone finishes as soon as it opens.
        app.config.dictation_hold = true;
        app.dictation.phase = Phase::Starting;
        let _ = app.update(hotkey(true, false));
        assert!(app.dictation.stop_requested);
        let _ = app.update(Message::Dictation(Action::Started(Ok(()))));
        assert_eq!(app.dictation.phase, Phase::Transcribing);
        // Typing that couldn't happen falls back to the clipboard.
        let _ = app.update(Message::Dictation(Action::Typed(
            Err("You switched windows, so bloop didn't type it.".into()),
            "words".into(),
        )));
        assert!(app.dictation.error.ends_with("Copied it instead."));
    }

    #[test]
    fn dictation_settings_validate_and_render() {
        use dictation::Action;
        let mut app = ready();
        let _ = app.update(Message::ShowPage(AppPage::Dictation));
        let _ = app.dashboard_view();
        let _ = app.update(Message::Dictation(Action::TypingShortcut(
            "Ctrl+Alt+D".into(),
        )));
        let _ = app.update(Message::Dictation(Action::PromptShortcut(
            "Ctrl+Alt+D".into(),
        )));
        let _ = app.update(Message::Dictation(Action::SaveShortcuts));
        assert_eq!(app.dictation.error, "Use two different shortcuts.");
        assert!(app.config.dictation_shortcut.is_empty());
        let _ = app.update(Message::Dictation(Action::PromptShortcut(
            "Ctrl+Alt+Shift+D".into(),
        )));
        let _ = app.update(Message::Dictation(Action::TypingShortcut(
            "Ctrl+Alt+D".into(),
        )));
        let _ = app.update(Message::Dictation(Action::SaveShortcuts));
        assert_eq!(app.config.dictation_shortcut, "Ctrl+Alt+D");
        assert_eq!(app.config.dictate_prompt_shortcut, "Ctrl+Alt+Shift+D");
        let _ = app.dashboard_view();
    }

    #[cfg(feature = "dictation")]
    #[test]
    fn mic_button_without_a_model_opens_the_dictation_page() {
        let mut app = ready();
        app.db_path = Some(
            std::env::temp_dir()
                .join("bloop-no-model")
                .join("bloop.sqlite3"),
        );
        let _ = app.update(Message::Dictation(dictation::Action::MicButton));
        assert_eq!(app.page, AppPage::Dictation);
        assert_eq!(app.dictation.phase, dictation::Phase::Idle);
        assert!(!app.dictation.notice.is_empty());
    }

    #[cfg(not(feature = "dictation"))]
    #[test]
    fn a_build_without_dictation_says_so() {
        let mut app = ready();
        let _ = app.update(Message::Dictation(dictation::Action::Hotkey {
            prompt: false,
            pressed: true,
        }));
        assert_eq!(app.dictation.phase, dictation::Phase::Idle);
        assert_eq!(app.presence.state(), State::Peek);
    }

    #[test]
    fn media_row_pill_and_controls() {
        let mut app = ready();
        assert!(app.media_row().is_none(), "nothing reported, nothing shown");
        let _ = app.update(Message::Platform(platform::Event::Media(
            platform::NowPlaying {
                track: Some(platform::Track {
                    title: "Song".into(),
                    artist: "Band".into(),
                    playing: true,
                    can_previous: true,
                    can_next: true,
                    can_toggle: true,
                    ..Default::default()
                }),
                volume: Some((0.5, false)),
            },
        )));
        assert!(app.media_row().is_some());
        assert_eq!(app.pill_status(), "♪ Song · Band");
        let _ = app.update(Message::Media(platform::MediaControl::SetVolume(0.2)));
        let _ = app.update(Message::Media(platform::MediaControl::ToggleMute));
        assert_eq!(app.now_playing.volume, Some((0.2, true)));
        let _ = app.update(Message::OpenClick);
        let _ = app.view(app.window.unwrap());
        // A paused track doesn't take over the pill.
        app.now_playing.track.as_mut().unwrap().playing = false;
        assert_ne!(app.pill_status(), "♪ Song · Band");
    }

    fn music_report(playing: bool, art: Option<u64>) -> Message {
        Message::Platform(platform::Event::Media(platform::NowPlaying {
            track: Some(platform::Track {
                title: "Song".into(),
                artist: "Band".into(),
                playing,
                can_previous: true,
                can_next: true,
                can_toggle: true,
                timeline: Some(platform::Timeline {
                    position: 30.0,
                    duration: 180.0,
                    reported: 0,
                    rate: 1.0,
                    can_seek: true,
                }),
                art: art.map(|id| platform::Art {
                    id,
                    width: 2,
                    height: 2,
                    rgba: std::sync::Arc::from(vec![255u8; 16]),
                }),
            }),
            volume: Some((0.5, false)),
        }))
    }

    /// Opens the notch on the Music slide and lets the opening settle.
    fn open_music(app: &mut Island) {
        hover(app);
        let _ = app.update(Message::OpenClick);
        let _ = app.update(Message::Slides(slides::Action::Show(slides::MUSIC)));
        assert!(app.is_open());
        assert_eq!(app.slides.panel, slides::Panel::Slides);
        run_frames(app, Instant::now(), 240);
        assert!(!app.moving());
    }

    #[test]
    fn progress_moves_on_from_the_report_only_while_playing() {
        let t = platform::Timeline {
            position: 30.0,
            duration: 180.0,
            reported: 0,
            rate: 1.0,
            can_seek: true,
        };
        assert_eq!(media::elapsed(&t, true, 0.0), 30.0);
        assert_eq!(media::elapsed(&t, true, 12.5), 42.5);
        assert_eq!(media::elapsed(&t, false, 12.5), 30.0, "paused holds");
        assert_eq!(
            media::elapsed(&t, true, 1000.0),
            180.0,
            "never past the end"
        );
        assert_eq!(media::elapsed(&t, true, -5.0), 30.0, "no going back");
        let fast = platform::Timeline { rate: 2.0, ..t };
        assert_eq!(media::elapsed(&fast, true, 10.0), 50.0);
        // A report 4 s old was true 4 s ago; unknown or implausible ages count as fresh.
        let now = Instant::now() + Duration::from_secs(60);
        assert_eq!(
            media::anchor_for(10_000, 14_000, now),
            now - Duration::from_secs(4)
        );
        assert_eq!(media::anchor_for(0, 14_000, now), now);
        assert_eq!(
            media::anchor_for(20_000, 14_000, now),
            now,
            "report from the future"
        );
        assert_eq!(
            media::anchor_for(1, 1 + 7 * 3600 * 1000, now),
            now,
            "far too old"
        );
        assert_eq!(media::clock(0.0), "0:00");
        assert_eq!(media::clock(65.9), "1:05");
        assert_eq!(media::clock(3725.0), "1:02:05");
    }

    #[test]
    fn progress_ticks_only_on_the_open_music_slide_while_playing() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        let _ = app.update(music_report(true, None));
        assert!(!app.progress_ticking(), "closed notch");
        assert!(!app.music_eq_live(), "closed notch");
        open_music(&mut app);
        assert!(app.progress_ticking());
        assert!(app.music_eq_live());
        // The tick only redraws: it isn't activity that keeps bloop awake.
        let before = app.last_activity;
        let _ = app.update(Message::Music(media::Action::Tick));
        assert_eq!(app.last_activity, before);
        let _ = app.update(music_report(false, None));
        assert!(!app.progress_ticking(), "paused");
        assert!(!app.music_eq_live(), "paused");
        let _ = app.update(music_report(true, None));
        let _ = app.update(Message::Slides(slides::Action::Show(0)));
        assert!(!app.progress_ticking(), "another slide");
        assert!(!app.music_eq_live(), "another slide");
        let _ = app.update(Message::Slides(slides::Action::Show(slides::MUSIC)));
        let _ = app.update(Message::Slides(slides::Action::OpenChat));
        assert!(!app.progress_ticking(), "the chat's card never ticks");
        assert!(!app.music_eq_live(), "the chat's card stays still");
        let _ = app.update(Message::Slides(slides::Action::OpenSlides));
        assert!(app.progress_ticking());
        let _ = app.update(Message::Music(media::Action::Drag(90.0)));
        assert!(!app.progress_ticking(), "no tick under a drag");
        app.config.reduce_motion = ReduceMotion::On;
        assert!(!app.music_eq_live(), "reduce motion keeps the bars still");
    }

    #[test]
    fn media_reports_do_not_keep_bloop_awake() {
        let mut app = ready();
        let before = app.last_activity;
        let _ = app.update(music_report(true, None));
        assert_eq!(app.last_activity, before);
        assert!(app.playing(), "the report itself is taken");
        // Using the controls still counts.
        let _ = app.update(Message::Media(platform::MediaControl::TogglePlay));
        assert!(app.last_activity > before);
    }

    #[test]
    fn closing_the_notch_or_a_new_track_drops_a_seek() {
        let mut app = ready();
        let _ = app.update(music_report(true, None));
        open_music(&mut app);
        let _ = app.update(Message::Music(media::Action::Drag(90.0)));
        // A fresh report of the same track leaves the drag alone.
        let _ = app.update(music_report(true, None));
        assert_eq!(app.music.seeking, Some(90.0));
        let _ = app.update(Message::Toggle);
        assert!(!app.is_open());
        assert_eq!(app.music.seeking, None, "closed");

        let _ = app.update(Message::Music(media::Action::Drag(90.0)));
        let Message::Platform(platform::Event::Media(mut next)) = music_report(true, None) else {
            unreachable!()
        };
        next.track.as_mut().unwrap().title = "Another song".into();
        let _ = app.update(Message::Platform(platform::Event::Media(next)));
        assert_eq!(app.music.seeking, None, "another track");
    }

    /// The open slides drawn off screen: the pixels (RGBA) and the size.
    #[cfg(windows)]
    fn draw_slides(app: &mut Island) -> (Vec<u8>, Size<u32>) {
        use iced::advanced::{Layout, layout, mouse, renderer, renderer::Headless, widget::Tree};
        style::load_weights();
        iced::advanced::graphics::text::font_system()
            .write()
            .unwrap()
            .load_font(std::borrow::Cow::Borrowed(icons::FONT_BYTES));
        app.icons_ready = true;
        app.slides.panel = slides::Panel::Slides;
        let size = app.size_for(Shape::Expanded);
        let mut renderer = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(<iced::Renderer as Headless>::new(
                style::REGULAR,
                16.0.into(),
                Some("tiny-skia"),
            ))
            .expect("the software renderer needs no GPU");
        let mut element = app.slides_content();
        let mut tree = Tree::new(&element);
        let node = element.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &layout::Limits::new(Size::ZERO, size),
        );
        element.as_widget().draw(
            &tree,
            &mut renderer,
            &iced::Theme::Dark,
            &renderer::Style {
                text_color: app.tokens().foreground,
            },
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            &iced::Rectangle::with_size(size),
        );
        let size = Size::new(size.width as u32, size.height as u32);
        let pixels = renderer.screenshot(size, 1.0, app.notch_fill());
        (pixels, size)
    }

    #[cfg(windows)]
    #[test]
    fn the_weather_sits_in_the_middle_of_its_tile() {
        let mut app = ready();
        app.config.weather = true;
        app.config.weather_place = Some(bloop::weather::Place {
            latitude: 0.0,
            longitude: 0.0,
            city: "Zitni Potok".into(),
        });
        app.slides.go_to(0, false);
        app.slides.weather = Some((
            bloop::weather::Weather {
                temperature: 4.0,
                code: 3,
                day: true,
            },
            Instant::now(),
        ));
        let (pixels, size) = draw_slides(&mut app);
        let at = |x: u32, y: u32| {
            let i = ((y * size.width + x) * 4) as usize;
            [pixels[i], pixels[i + 1], pixels[i + 2]]
        };
        // The weather tile: right of the gap in the middle, below the tabs, inside its corners.
        let (left, right) = (size.width / 2 + 24, size.width - SHOULDER as u32 - 16 - 20);
        let (top, bottom) = (size.height - 14 - 130, size.height - 14 - 12);
        let tile = at(left, bottom);
        let ink = |x: u32, y: u32| at(x, y).iter().zip(tile).any(|(a, b)| a.abs_diff(b) > 40);
        let columns: Vec<u32> = (left..right)
            .filter(|&x| (top..bottom).any(|y| ink(x, y)))
            .collect();
        let rows: Vec<u32> = (top..bottom)
            .filter(|&y| (left..right).any(|x| ink(x, y)))
            .collect();
        let middle = |v: &[u32]| (v[0] + v[v.len() - 1]) as f32 / 2.0;
        // The tiles split the width inside the 16 px margins, with 8 px between them.
        let inner = size.width as f32 - 2.0 * (SHOULDER + 16.0);
        let centre = size.width as f32 - SHOULDER - 16.0 - (inner - 8.0) / 4.0;
        assert!(
            (middle(&columns) - centre).abs() < 4.0,
            "{columns:?} {centre}"
        );
        // Above and below: the tile runs from under the tabs to 14 px above the edge.
        let space = (rows[0], size.height - 14 - rows[rows.len() - 1]);
        assert!(space.1 > 20 && rows[0] > top, "{space:?}");
    }

    #[test]
    fn a_seek_without_a_release_settles_by_itself() {
        // The arrow keys and Ctrl + wheel move the slider but never release it.
        let mut app = ready();
        let _ = app.update(music_report(true, None));
        open_music(&mut app);
        let _ = app.update(Message::Music(media::Action::Drag(60.0)));
        let first = app.music.seek_generation;
        let _ = app.update(Message::Music(media::Action::Drag(90.0)));
        let _ = app.update(Message::Music(media::Action::Settle(first)));
        assert_eq!(app.music.seeking, Some(90.0), "an older move's timer");
        let _ = app.update(Message::Music(media::Action::Settle(first + 1)));
        assert_eq!(app.music.seeking, None);
        let timeline = app.now_playing.track.as_ref().unwrap().timeline.unwrap();
        assert_eq!(timeline.position, 90.0);
        assert!(app.progress_ticking(), "the bar moves on again");
    }

    #[test]
    fn seek_drag_shows_the_new_position_and_sends_once() {
        let mut app = ready();
        let _ = app.update(music_report(true, None));
        let _ = app.update(Message::Music(media::Action::Drag(90.0)));
        assert_eq!(app.music.seeking, Some(90.0));
        let _ = app.update(Message::Music(media::Action::Release));
        assert_eq!(app.music.seeking, None);
        let timeline = app.now_playing.track.as_ref().unwrap().timeline.unwrap();
        assert_eq!(timeline.position, 90.0);
        // A second release without a drag does nothing.
        let _ = app.update(Message::Music(media::Action::Release));
        assert_eq!(app.music.seeking, None);
    }

    #[test]
    fn play_morph_and_skip_nudge_spring_and_settle() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        let _ = app.update(music_report(false, None));
        open_music(&mut app);
        assert_eq!(app.music.play.value, 0.0);
        let _ = app.update(music_report(true, None));
        assert!(app.music.moving(), "the glyphs cross-fade");
        assert!(app.moving(), "and ask for frames");
        let mut at = run_frames(&mut app, Instant::now(), 4);
        let mid = app.music.play.value;
        assert!(mid > 0.0 && mid < 100.0, "{mid}");
        at = run_frames(&mut app, at, 120);
        assert_eq!(app.music.play.value, 100.0);
        assert!(!app.moving(), "settled: no more frames");
        // Next nudges the title forward 8-12 px and springs back.
        let _ = app.update(Message::Media(platform::MediaControl::Next));
        let mut peak: f32 = 0.0;
        for _ in 0..120 {
            at = run_frames(&mut app, at, 1);
            peak = peak.max(app.music.nudge.value);
        }
        assert!((8.0..=12.0).contains(&peak), "peak {peak}");
        assert_eq!(app.music.nudge.value, 0.0);
        assert!(!app.moving());
        let _ = app.update(Message::Media(platform::MediaControl::Previous));
        let mut low: f32 = 0.0;
        for _ in 0..120 {
            at = run_frames(&mut app, at, 1);
            low = low.min(app.music.nudge.value);
        }
        assert!((-12.0..=-8.0).contains(&low), "low {low}");
        // Mute cross-fades too.
        let _ = app.update(Message::Media(platform::MediaControl::ToggleMute));
        assert!(app.music.moving());
        run_frames(&mut app, at, 120);
        assert_eq!(app.music.mute.value, 100.0);
        assert!(!app.moving());
    }

    #[test]
    fn music_motion_snaps_with_reduce_motion_or_a_closed_notch() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::Off;
        // Closed: nothing shows the motion, so it jumps.
        let _ = app.update(music_report(true, None));
        assert_eq!(app.music.play.value, 100.0);
        assert!(!app.music.moving());
        let _ = app.update(Message::Media(platform::MediaControl::Next));
        assert!(!app.music.moving(), "no nudge while closed");
        app.config.reduce_motion = ReduceMotion::On;
        open_music(&mut app);
        let _ = app.update(music_report(false, None));
        assert_eq!(app.music.play.value, 0.0);
        let _ = app.update(Message::Media(platform::MediaControl::Next));
        let _ = app.update(Message::Media(platform::MediaControl::ToggleMute));
        assert_eq!(app.music.mute.value, 100.0);
        assert!(!app.music.moving(), "reduce motion: no nudge, no fades");
        // A spring caught mid-way by reduce motion snaps on the next frame.
        app.music.nudge.velocity = 400.0;
        let _ = app.update(Message::Frame(Instant::now()));
        assert!(!app.music.moving());
        assert_eq!(app.music.nudge.value, 0.0);
    }

    #[test]
    fn art_uploads_once_per_picture() {
        let mut app = ready();
        let _ = app.update(music_report(true, Some(7)));
        let first = app.music_art_id().unwrap();
        assert_eq!(first.0, 7);
        let _ = app.update(music_report(false, Some(7)));
        assert_eq!(
            app.music_art_id().unwrap(),
            first,
            "same picture, same handle"
        );
        let _ = app.update(music_report(true, Some(8)));
        assert_eq!(app.music_art_id().unwrap().0, 8);
        let _ = app.update(music_report(true, None));
        assert!(
            app.music_art_id().is_none(),
            "falls back to the equalizer tile"
        );
        // Both layouts build with and without art.
        open_music(&mut app);
        assert!(app.music_card().is_some());
        let _ = app.view(app.window.unwrap());
        let _ = app.update(music_report(true, Some(9)));
        assert!(app.media_row().is_some());
        let _ = app.view(app.window.unwrap());
    }

    /// The overlay's pending send, as its timer would deliver it.
    fn send_heard(app: &mut Island) {
        let generation = app.talk_generation();
        let _ = app.update(Message::Talk(talk::Action::Send(generation)));
    }

    #[test]
    fn wake_requests_show_bloop_then_send_after_a_moment() {
        use wake::{Action, WakeEvent};
        let mut app = ready();
        let wake = |e| Message::Wake(Action::Event(e));
        let _ = app.update(wake(WakeEvent::Woke));
        assert_eq!(app.talk.phase, talk::Phase::Listening);
        assert!(
            app.talk.window.is_some(),
            "the overlay window is being made"
        );
        // A quick command runs locally, and Bloop says what was done.
        let _ = app.update(wake(WakeEvent::Request(
            "remind me in 5 minutes to stretch".into(),
        )));
        assert!(app.status.starts_with("Reminder set for"), "{}", app.status);
        assert!(app.request.is_none());
        assert!(matches!(
            &app.talk.phase,
            talk::Phase::Said(Mood::Happy, said) if said.starts_with("Reminder set for")
        ));
        // Anything else is shown first, not sent yet…
        app.input = "my draft".into();
        let _ = app.update(wake(WakeEvent::Request("what's a monad".into())));
        assert_eq!(app.talk.phase, talk::Phase::Heard("what's a monad".into()));
        assert!(app.request.is_none(), "not sent during the cancel window");
        // …a stale timer does nothing…
        let _ = app.update(Message::Talk(talk::Action::Send(0)));
        assert!(app.request.is_none());
        // …then it's sent, the draft stays, and the chat doesn't open.
        send_heard(&mut app);
        assert!(app.request.is_some());
        assert_eq!(app.turns.last().unwrap().user, "what's a monad");
        assert_eq!(app.input, "my draft", "a draft is kept");
        assert!(!app.is_open());
        assert_eq!(app.talk.phase, talk::Phase::Replying);
        assert_eq!(
            app.talk_mood().0,
            Mood::Thinking,
            "thinking until text comes"
        );
        let id = app.request_id;
        let _ = app.update(Message::Chunk(id, StreamEvent::Delta("A monad is".into())));
        app.finish_reveal();
        assert_eq!(app.talk_mood().0, Mood::Talking);
        let _ = app.update(Message::Finished(id, Ok(())));
        app.finish_reveal();
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(app.talk.phase, talk::Phase::Done);
        let _ = app.update(wake(WakeEvent::Error("No microphone found".into())));
        assert_eq!(app.wake.error, "No microphone found");
    }

    #[test]
    fn late_events_from_a_stopped_listener_are_dropped() {
        use wake::{Action, WakeEvent};
        let mut app = ready();
        // No listener (switched off, or never started): a late request from its thread
        // must not show the overlay or be sent.
        let _ = app.update(Message::Wake(Action::From(
            0,
            WakeEvent::Request("what's a monad".into()),
        )));
        assert_eq!(app.talk.phase, talk::Phase::Hidden);
        assert!(app.request.is_none());
    }

    #[test]
    fn closing_bloop_while_he_listens_drops_the_request() {
        use wake::{Action, WakeEvent};
        let mut app = ready();
        let _ = app.update(Message::Wake(Action::Event(WakeEvent::Woke)));
        let _ = app.update(Message::Talk(talk::Action::Close));
        let _ = app.update(Message::Wake(Action::Event(WakeEvent::Request(
            "what's a monad".into(),
        ))));
        assert_eq!(app.talk.phase, talk::Phase::Hidden, "not reopened");
        let generation = app.talk_generation();
        let _ = app.update(Message::Talk(talk::Action::Send(generation)));
        assert!(app.request.is_none(), "never sent");
        // The next wake works as usual.
        let _ = app.update(Message::Wake(Action::Event(WakeEvent::Request(
            "what's a monad".into(),
        ))));
        assert!(matches!(app.talk.phase, talk::Phase::Heard(_)));
    }

    #[test]
    fn fullscreen_sends_bloop_away_and_nothing_pending_is_sent() {
        use wake::{Action, WakeEvent};
        let mut app = ready();
        let _ = app.update(Message::Wake(Action::Event(WakeEvent::Request(
            "what's a monad".into(),
        ))));
        let generation = app.talk_generation();
        let _ = app.present(Event::Fullscreen(true));
        let _ = app.update(Message::Tick(Instant::now()));
        assert_eq!(app.talk.phase, talk::Phase::Hidden);
        let _ = app.update(Message::Talk(talk::Action::Send(generation)));
        assert!(app.request.is_none(), "the heard request isn't sent");
        // Listening when fullscreen starts: the request that follows is dropped.
        let _ = app.present(Event::Fullscreen(false));
        let _ = app.update(Message::Wake(Action::Event(WakeEvent::Woke)));
        let _ = app.present(Event::Fullscreen(true));
        let _ = app.update(Message::Tick(Instant::now()));
        let _ = app.present(Event::Fullscreen(false));
        let _ = app.update(Message::Wake(Action::Event(WakeEvent::Request(
            "what's a monad".into(),
        ))));
        assert_eq!(app.talk.phase, talk::Phase::Hidden);
    }

    #[test]
    fn a_heard_request_is_never_sent_to_another_chat() {
        use wake::{Action, WakeEvent};
        let mut app = ready();
        let _ = app.update(Message::Wake(Action::Event(WakeEvent::Request(
            "what's a monad".into(),
        ))));
        app.chat.id += 1;
        send_heard(&mut app);
        assert!(app.request.is_none());
        assert!(matches!(app.talk.phase, talk::Phase::Said(Mood::Oops, _)));
    }

    #[test]
    fn a_heard_request_can_be_cancelled() {
        use wake::{Action, WakeEvent};
        let mut app = ready();
        let _ = app.update(Message::Wake(Action::Event(WakeEvent::Request(
            "tell me a joke".into(),
        ))));
        let generation = app.talk_generation();
        let _ = app.update(Message::Talk(talk::Action::Close));
        assert_eq!(app.talk.phase, talk::Phase::Hidden);
        let _ = app.update(Message::Talk(talk::Action::Send(generation)));
        assert!(app.request.is_none(), "cancelled requests are never sent");
        assert!(app.turns.is_empty());
    }

    #[test]
    fn a_wake_request_fills_the_prompt_when_it_is_busy() {
        use wake::{Action, WakeEvent};
        let mut app = ready();
        app.editing = true;
        app.input = "fixed".into();
        let _ = app.update(Message::Wake(Action::Event(WakeEvent::Request(
            "what's a monad".into(),
        ))));
        send_heard(&mut app);
        assert!(app.request.is_none(), "an edit in progress is never sent");
        assert_eq!(app.input, "fixed what's a monad");
        assert!(app.is_open());
        assert_eq!(app.talk.phase, talk::Phase::Hidden);
    }

    #[test]
    fn a_wake_request_that_cant_be_sent_says_why() {
        use wake::{Action, WakeEvent};
        let mut app = ready();
        app.config.endpoint = "not a url".into();
        let _ = app.update(Message::Wake(Action::Event(WakeEvent::Request(
            "what's a monad".into(),
        ))));
        send_heard(&mut app);
        assert!(app.request.is_none());
        assert!(
            matches!(&app.talk.phase, talk::Phase::Said(Mood::Oops, why) if !why.is_empty()),
            "{:?}",
            app.talk.phase
        );
    }

    #[test]
    fn opening_the_chat_takes_over_from_the_overlay() {
        use wake::{Action, WakeEvent};
        let mut app = ready();
        let _ = app.update(Message::Wake(Action::Event(WakeEvent::Request(
            "what's a monad".into(),
        ))));
        send_heard(&mut app);
        let _ = app.update(Message::Talk(talk::Action::OpenChat));
        assert!(app.is_open());
        assert_eq!(app.talk.phase, talk::Phase::Hidden);
        // A miss shows a short line that leaves on its own.
        let _ = app.update(Message::Wake(Action::Event(WakeEvent::Missed)));
        assert!(matches!(app.talk.phase, talk::Phase::Said(Mood::Oops, _)));
        let generation = app.talk_generation();
        let _ = app.update(Message::Talk(talk::Action::Dismiss(generation)));
        assert_eq!(app.talk.phase, talk::Phase::Hidden);
        // Switching "Hey bloop" off lets go of the overlay too.
        let _ = app.update(Message::Wake(Action::Event(WakeEvent::Woke)));
        let _ = app.update(Message::Wake(Action::Toggle(false)));
        assert_eq!(app.talk.phase, talk::Phase::Hidden);
    }

    #[test]
    fn a_wake_pauses_the_media_and_resumes_it_when_bloop_is_done() {
        use wake::{Action, WakeEvent};
        let mut app = ready();
        app.now_playing.track = Some(platform::Track {
            title: "Song".into(),
            playing: true,
            ..Default::default()
        });
        assert!(
            !app.wake_paused(),
            "media playing doesn't stop the listener"
        );
        let _ = app.update(Message::Wake(Action::Event(WakeEvent::Woke)));
        assert!(app.talk.paused_media);
        let _ = app.update(Message::Wake(Action::Event(WakeEvent::Missed)));
        assert!(app.talk.paused_media, "still Bloop's turn");
        let generation = app.talk_generation();
        let _ = app.update(Message::Talk(talk::Action::Dismiss(generation)));
        assert!(!app.talk.paused_media, "resumed when he's done");
        // Nothing playing: nothing to pause or resume.
        app.now_playing.track = None;
        let _ = app.update(Message::Wake(Action::Event(WakeEvent::Woke)));
        assert!(!app.talk.paused_media);
    }

    #[test]
    fn the_overlay_draws_every_phase() {
        let mut app = ready();
        let id = window::Id::unique();
        app.talk.window = Some(id);
        for phase in [
            talk::Phase::Listening,
            talk::Phase::Heard("what's a monad".into()),
            talk::Phase::Replying,
            talk::Phase::Done,
            talk::Phase::Said(Mood::Oops, "Sorry".into()),
        ] {
            app.talk.phase = phase;
            assert_eq!(app.view(id).as_widget().size().width, Length::Fill);
        }
    }

    #[test]
    fn wake_toggle_without_a_model_explains_and_does_not_listen() {
        let mut app = ready();
        app.db_path = Some(
            std::env::temp_dir()
                .join("bloop-no-model")
                .join("bloop.sqlite3"),
        );
        let _ = app.update(Message::Wake(wake::Action::Toggle(true)));
        assert!(app.config.wake_word);
        assert!(
            app.dictation.notice.contains("Fast model"),
            "{}",
            app.dictation.notice
        );
        // With dictation built in, switching it on fetches the Fast model it needs.
        assert_eq!(
            app.dictation.download.is_some(),
            bloop::dictation::AVAILABLE
        );
        let _ = app.update(Message::ShowPage(AppPage::Dictation));
        let _ = app.dashboard_view();
    }

    fn fake_usage() -> usage::Snapshot {
        usage::Snapshot {
            codex: Ok(Some(usage::CodexLimits {
                plan: Some("plus".into()),
                primary: Some(usage::Window {
                    used_percent: 95.0,
                    window_minutes: 300,
                    resets_at: Some(i64::MAX),
                }),
                secondary: None,
                seen_at: None,
            })),
            claude: Err("Couldn't read".into()),
            taken_at: std::time::SystemTime::now(),
        }
    }

    #[test]
    fn usage_page_reads_once_on_entry_and_renders_results() {
        let mut app = ready();
        app.usage_reader = fake_usage;
        let _ = app.update(Message::OpenWindow);
        let _ = app.update(Message::ShowPage(AppPage::Usage));
        assert!(app.usage_loading, "opening the page starts a read");
        // Refresh while a read is running doesn't start another.
        let _ = app.update(Message::RefreshUsage);
        assert!(app.usage_loading);
        let _ = app.dashboard_view();
        let _ = app.update(Message::UsageLoaded(Box::new(fake_usage())));
        assert!(!app.usage_loading);
        assert!(matches!(&app.usage, Some(s) if s.claude.is_err()));
        let _ = app.dashboard_view();
        // Staying on the page doesn't re-read; Refresh does.
        let _ = app.update(Message::ShowPage(AppPage::Usage));
        assert!(!app.usage_loading);
        let _ = app.update(Message::RefreshUsage);
        assert!(app.usage_loading);
    }

    #[test]
    fn notch_settings_icon_opens_dashboard_home() {
        let mut app = ready();
        let _ = app.update(Message::OpenWindow);
        assert!(app.app_window.is_some());
        assert_eq!(app.page, AppPage::Home);
    }

    #[test]
    fn reopening_keeps_unsaved_model_draft() {
        let mut app = ready();
        let _ = app.update(Message::OpenWindow);
        let _ = app.update(Message::ShowPage(AppPage::Model));
        let _ = app.update(Message::Model("draft-model".into()));
        let _ = app.update(Message::OpenWindow);
        assert_eq!(app.draft_config.model, "draft-model");
        assert_eq!(app.page, AppPage::Model);
    }

    #[test]
    fn opening_a_closed_window_resets_the_draft_and_page() {
        let mut app = ready();
        let _ = app.update(Message::OpenWindow);
        let _ = app.update(Message::ShowPage(AppPage::Model));
        let _ = app.update(Message::Model("draft-model".into()));
        let id = app.app_window.unwrap();
        let _ = app.update(Message::CloseRequested(id));
        let _ = app.update(Message::OpenWindow);
        assert_eq!(app.draft_config.model, app.config.model);
        assert_eq!(app.page, AppPage::Home);
    }

    #[test]
    fn appearance_changes_apply_live() {
        let mut app = ready();
        let _ = app.update(Message::OpenWindow);
        let _ = app.update(Message::SetNotchWidth(NotchWidth::L));
        assert_eq!(app.config.notch_width, NotchWidth::L);
    }

    #[test]
    fn dashboard_pages_have_titles_and_subset_icons() {
        assert_eq!(AppPage::Shortcut.title(), "Shortcut & startup");
        assert_eq!(AppPage::Home.icon(), Icon::Sparkles);
        assert_eq!(AppPage::About.icon(), Icon::Info);
    }

    #[test]
    fn look_changes_apply_and_persist_live() {
        let mut app = ready();
        let _ = app.update(Message::SetAccent(Accent::Teal));
        assert_eq!(app.config.accent, Accent::Teal);
        assert_eq!(app.draft_config.accent, Accent::Teal);
        assert_eq!(
            app.tokens().primary,
            iced::Color::from_rgb8(0x0d, 0x94, 0x88)
        );
        let _ = app.update(Message::SetTheme(ThemeChoice::System));
        assert_eq!(app.config.theme, ThemeChoice::System);
        let _ = app.update(Message::SetFeel(Feel::Calm));
        assert_eq!(app.config.motion, Feel::Calm);
        let _ = app.update(Message::SetReduceMotion(ReduceMotion::On));
        assert_eq!(app.config.reduce_motion, ReduceMotion::On);
        let _ = app.update(Message::SetMascot(false));
        assert!(!app.config.mascot);
    }

    #[test]
    fn notch_width_change_resizes_the_notch() {
        let mut app = ready();
        app.config.reduce_motion = ReduceMotion::On;
        let _ = app.present(Event::Shortcut);
        assert_eq!(app.size().width, 540.0);
        let _ = app.update(Message::SetNotchWidth(NotchWidth::L));
        assert_eq!(app.canvas_size().width, 600.0 + OVERSHOOT_ROOM);
        assert_eq!(app.size().width, 600.0);
        let _ = app.update(Message::SetNotchPosition(NotchPosition::Right));
        assert_eq!(
            app.notch_rect().x + app.size().width,
            app.canvas_size().width,
            "the widest panel stays flush with the right edge, the bounce room on its left"
        );
    }

    #[test]
    fn hover_delay_applies_to_presence() {
        let mut app = ready();
        let _ = app.update(Message::SetHoverDelay(300));
        assert_eq!(app.config.hover_delay_ms, 300);
        let start = Instant::now();
        let _ = app.present_at(Event::CursorEntered, start);
        let _ = app.present_at(Event::Tick, start + Duration::from_millis(200));
        assert_ne!(
            app.presence.state(),
            State::Hover,
            "still waiting at 200 ms"
        );
        let _ = app.present_at(Event::Tick, start + Duration::from_millis(310));
        assert_eq!(app.presence.state(), State::Hover);
    }

    #[test]
    fn prepared_notch_stays_hidden_behind_a_fullscreen_app() {
        let mut app = ready();
        let id = app.window.unwrap();
        app.presence.on(Event::Fullscreen(true), Instant::now());
        assert_eq!(app.presence.state(), State::Hidden);
        assert_eq!(
            app.update(Message::NotchPrepared(id)).units(),
            0,
            "stays hidden"
        );
        app.presence.on(Event::Fullscreen(false), Instant::now());
        assert!(app.update(Message::NotchPrepared(id)).units() > 0, "shown");
    }

    #[test]
    fn copy_that_cant_update_itself_links_to_the_release() {
        let mut app = ready();
        app.can_self_update = || false;
        let _ = app.update(Message::UpdateChecked(true, Ok(Some(sample_release()))));
        assert_eq!(app.update_state, UpdateState::Idle, "nothing downloads");
        assert_eq!(app.release_page, Some(sample_release().version));
        assert!(app.update_status().ends_with("available"));
        let _ = app.update(Message::UpdateChecked(true, Ok(None)));
        assert_eq!(app.release_page, None, "nothing newer any more");
    }

    fn sample_release() -> Release {
        Release {
            version: Version::parse("0.9.0").unwrap(),
            installer_url: "https://github.com/LaurentMaxhuni/bloop/releases/download/v0.9.0/bloop-setup-0.9.0.exe".into(),
            checksum_url: "https://github.com/LaurentMaxhuni/bloop/releases/download/v0.9.0/bloop-setup-0.9.0.exe.sha256".into(),
            size: 1000,
        }
    }

    fn ready_update() -> Message {
        Message::UpdateReady(Ok((
            Version::parse("0.9.0").unwrap(),
            PathBuf::from("C:/x/bloop-setup-0.9.0.exe"),
        )))
    }

    #[test]
    fn scheduled_check_failure_is_silent() {
        let mut app = ready();
        let _ = app.update(Message::UpdateChecked(false, Err("offline".into())));
        assert_eq!(app.update_state, UpdateState::Idle);
        assert!(app.update_status().contains("Up to date") || app.update_status().is_empty());
    }

    #[test]
    fn failed_scheduled_check_retries_soon_then_backs_off() {
        let mut app = ready();
        let start = Instant::now() + Duration::from_secs(60);
        let check_at = |app: &mut Island, at: Instant| {
            app.update_state = UpdateState::Idle;
            let _ = app.update(Message::UpdateTick(at));
            app.update_state == UpdateState::Checking
        };
        assert!(check_at(&mut app, start));
        // Offline at sign-in: try again in 5 minutes, not 6 hours.
        let _ = app.update(Message::UpdateChecked(false, Err("offline".into())));
        let first = Instant::now();
        assert!(!check_at(&mut app, first + Duration::from_secs(4 * 60)));
        assert!(check_at(&mut app, first + Duration::from_secs(5 * 60 + 1)));
        // Again offline: 10 minutes.
        let _ = app.update(Message::UpdateChecked(false, Err("offline".into())));
        let second = Instant::now();
        assert!(!check_at(&mut app, second + Duration::from_secs(9 * 60)));
        assert!(check_at(
            &mut app,
            second + Duration::from_secs(10 * 60 + 1)
        ));
        // A failed download is retried the same way, and success resets the delay.
        let _ = app.update(Message::UpdateReady(Err("connection reset".into())));
        let third = Instant::now();
        assert!(check_at(&mut app, third + Duration::from_secs(20 * 60 + 1)));
        let _ = app.update(Message::UpdateChecked(false, Ok(None)));
        assert_eq!(app.update_failures, 0);
        assert!(!check_at(
            &mut app,
            third + Duration::from_secs(5 * 60 * 60)
        ));
    }

    #[test]
    fn many_failures_never_wait_longer_than_the_schedule() {
        let mut app = ready();
        for _ in 0..40 {
            app.next_check = Instant::now() + UPDATE_EVERY * 2;
            let _ = app.update(Message::UpdateChecked(false, Err("offline".into())));
        }
        assert!(app.next_check <= Instant::now() + UPDATE_EVERY);
    }

    #[test]
    fn manual_check_failure_shows_error() {
        let mut app = ready();
        let _ = app.update(Message::UpdateChecked(true, Err("offline".into())));
        assert!(matches!(app.update_state, UpdateState::Failed(_)));
        assert_eq!(app.update_status(), "Couldn't check for updates: offline");
    }

    #[test]
    fn newer_release_starts_download() {
        let mut app = ready();
        let _ = app.update(Message::UpdateChecked(false, Ok(Some(sample_release()))));
        assert_eq!(
            app.update_state,
            UpdateState::Downloading(Version::parse("0.9.0").unwrap(), 0)
        );
        let _ = app.update(Message::UpdateProgress(
            Version::parse("0.9.0").unwrap(),
            42,
        ));
        assert_eq!(app.update_status(), "Downloading 0.9.0 (42 %)");
    }

    #[test]
    fn ready_peeks_unless_replying() {
        let mut app = ready();
        app.input = "hello".into();
        let _task = app.update(Message::Send);
        assert!(app.request.is_some());
        let _ = app.update(ready_update());
        assert_ne!(
            app.presence.message(),
            Some("Update 0.9.0 ready — click to restart")
        );
        let id = app.request_id;
        let _ = app.update(Message::Finished(id, Ok(())));
        assert_eq!(
            app.presence.message(),
            Some("Update 0.9.0 ready — click to restart")
        );
        assert_eq!(app.update_status(), "0.9.0 ready");
    }

    #[test]
    fn pill_click_while_busy_reopens_panel() {
        let mut app = ready();
        let _ = app.update(Message::Toggle);
        app.input = "hello".into();
        let _task = app.update(Message::Send);
        let _ = app.update(Message::Toggle);
        assert_eq!(
            app.presence.state(),
            State::Peek,
            "pill stays out while replying"
        );
        let _ = app.update(Message::OpenClick);
        assert_eq!(app.presence.state(), State::Open);
    }

    #[test]
    fn ready_peek_waits_for_the_panel_to_close() {
        let mut app = ready();
        let _ = app.update(Message::Toggle);
        assert!(app.is_open());
        let _ = app.update(ready_update());
        let _ = app.update(Message::Toggle);
        assert_eq!(app.presence.state(), State::Peek);
        assert_eq!(
            app.presence.message(),
            Some("Update 0.9.0 ready — click to restart")
        );
    }

    #[test]
    fn hover_pill_does_not_promise_a_restart() {
        let mut app = ready();
        let _ = app.update(ready_update());
        // The peek ends; afterwards hovering shows the pill without "click to restart".
        let _ = app.present_at(Event::Tick, Instant::now() + Duration::from_secs(10));
        assert_eq!(app.pill_status(), "Update 0.9.0 ready");
        app.status = "Could not save: disk full".into();
        assert_ne!(
            app.pill_status(),
            "Update 0.9.0 ready",
            "warnings still win"
        );
    }

    #[test]
    fn install_failure_keeps_bloop_open() {
        let mut app = ready();
        app.installer_launcher = |_| Err("blocked by antivirus".into());
        let _ = app.update(ready_update());
        let _ = app.update(Message::InstallUpdate);
        assert!(!app.quitting);
        assert!(matches!(app.update_state, UpdateState::Failed(_)));
        assert!(app.update_status().contains("blocked by antivirus"));
    }

    #[test]
    fn auto_update_off_skips_scheduled_checks() {
        let mut app = ready();
        let later = Instant::now() + Duration::from_secs(60);
        app.config.auto_update = false;
        let _ = app.update(Message::UpdateTick(later));
        assert_eq!(app.update_state, UpdateState::Idle);
        app.config.auto_update = true;
        let _ = app.update(Message::UpdateTick(later));
        assert_eq!(app.update_state, UpdateState::Checking);
        // Not again until six hours later.
        app.update_state = UpdateState::Idle;
        let _ = app.update(Message::UpdateTick(later + Duration::from_secs(60)));
        assert_eq!(app.update_state, UpdateState::Idle);
    }

    #[test]
    fn badge_names_the_cli() {
        let mut app = ready();
        app.config.provider = Provider::ClaudeCode;
        app.config.model = String::new();
        assert_eq!(app.badge_text(), "Cloud · Claude Code");
        app.config.model = "sonnet".into();
        assert_eq!(app.badge_text(), "Cloud · Claude Code · sonnet");
        app.config = Config::default();
        assert_eq!(app.badge_text(), "Local · qwen3:4b");
    }

    #[test]
    fn rerunning_setup_keeps_a_custom_endpoint() {
        let mut app = ready();
        app.config = Config {
            provider: Provider::OpenAi,
            endpoint: "https://api.example.com/v1".into(),
            model: "my-model".into(),
            onboarded: true,
            ..Config::default()
        };
        let _ = app.update(Message::ShowSetup);
        let _ = app.update(Message::Detected(found()));
        let _ = app.update(Message::OnboardSkip);
        assert_eq!(app.config.provider, Provider::OpenAi);
        assert_eq!(app.config.endpoint, "https://api.example.com/v1");
        assert_eq!(app.config.model, "my-model");
    }

    #[test]
    fn rerunning_setup_keeps_the_cli_model() {
        let mut app = ready();
        app.config = Config {
            provider: Provider::ClaudeCode,
            endpoint: String::new(),
            model: "sonnet".into(),
            onboarded: true,
            ..Config::default()
        };
        let _ = app.update(Message::ShowSetup);
        let _ = app.update(Message::Detected(found()));
        let _ = app.update(Message::OnboardSkip);
        assert_eq!(app.config.provider, Provider::ClaudeCode);
        assert_eq!(app.config.model, "sonnet");
    }

    #[test]
    fn finishing_setup_with_a_cli_keeps_it() {
        let mut app = first_launch();
        let _ = app.update(Message::Detected(found()));
        let _ = app.update(Message::PickChoice(found()[1].clone()));
        let _ = app.update(Message::OnboardSkip);
        assert_eq!(app.config.provider, Provider::ClaudeCode);
        assert!(app.config.onboarded);
    }

    #[test]
    fn show_setup_again_reopens_step_one() {
        let mut app = first_launch();
        let _ = app.update(Message::OnboardSkip);
        let _ = app.update(Message::ShowSetup);
        assert_eq!(app.onboarding.as_ref().unwrap().step(), Step::Welcome);
        assert!(!app.config.onboarded);
        assert!(app.app_window.is_some());
        assert!(app.window.is_some());
    }

    fn loaded_onboarded() -> Message {
        loaded_msg(Ok(storage::Loaded {
            config: Config {
                onboarded: true,
                ..Config::default()
            },
            ..Default::default()
        }))
    }

    #[test]
    fn background_start_opens_only_the_notch() {
        let mut app = Island::new(Launch::Background).0;
        let _ = app.update(loaded_onboarded());
        assert!(app.window.is_some());
        assert!(app.app_window.is_none());
    }

    #[test]
    fn manual_start_opens_notch_and_window() {
        let mut app = Island::new(Launch::Manual).0;
        let _ = app.update(loaded_onboarded());
        assert!(app.window.is_some());
        assert!(app.app_window.is_some());
    }

    #[test]
    fn open_window_twice_keeps_one_window() {
        let mut app = ready();
        let _ = app.update(Message::OpenWindow);
        let first = app.app_window;
        let _ = app.update(Message::OpenWindow);
        assert_eq!(app.app_window, first);
    }

    #[test]
    fn closing_app_window_keeps_running() {
        let mut app = ready();
        let _ = app.update(Message::OpenWindow);
        let id = app.app_window.unwrap();
        let _ = app.update(Message::CloseRequested(id));
        assert!(app.app_window.is_none());
        assert!(!app.quitting);
    }

    /// Cursor enters window `id`, then the hover delay passes.
    fn hover_in(app: &mut Island, id: window::Id) {
        let _ = app.update(Message::Cursor(id, true));
        let _ = app.update(Message::Deadline(
            Instant::now() + Duration::from_millis(200),
        ));
    }

    #[test]
    fn app_window_cursor_does_not_touch_the_notch() {
        let mut app = ready();
        let _ = app.update(Message::OpenWindow);
        let id = app.app_window.unwrap();
        hover_in(&mut app, id);
        assert_eq!(app.presence.state(), State::Sliver);
        // The same hover over the notch does pop the pill.
        let notch = app.window.unwrap();
        hover_in(&mut app, notch);
        assert_eq!(app.presence.state(), State::Hover);
    }

    #[test]
    fn app_window_focus_loss_leaves_the_notch_open() {
        let mut app = ready();
        let notch = app.window.unwrap();
        let _ = app.update(Message::Toggle);
        assert!(app.is_open());
        let _ = app.update(Message::OpenWindow);
        let id = app.app_window.unwrap();
        let _ = app.update(Message::Focus(id, false));
        assert!(app.is_open());
        // The notch losing focus still dismisses it.
        let _ = app.update(Message::Focus(notch, false));
        assert!(!app.is_open());
    }

    #[test]
    fn escape_in_app_window_leaves_the_notch_alone() {
        let mut app = ready();
        let notch = app.window.unwrap();
        let _ = app.update(Message::Cursor(notch, true));
        let _ = app.update(Message::Deadline(
            Instant::now() + Duration::from_millis(200),
        ));
        let _ = app.update(Message::OpenClick);
        assert!(app.is_open());
        let _ = app.update(Message::OpenWindow);
        let id = app.app_window.unwrap();
        let _ = app.update(Message::Escape(id));
        assert!(app.is_open());
    }

    #[test]
    fn closing_the_notch_still_quits() {
        let mut app = ready();
        let notch = app.window.unwrap();
        let _ = app.update(Message::CloseRequested(notch));
        assert!(app.quitting);
    }

    mod shortcut_recording {
        use super::*;
        use iced::keyboard::{
            Key, Modifiers,
            key::{Code, Named, NativeCode, Physical},
        };

        /// Settings saves queue as jobs, and the app window shows Shortcut & startup.
        fn recording_app() -> Island {
            let mut app = queued_storage();
            app.app_window = Some(window::Id::unique());
            app.page = AppPage::Shortcut;
            app
        }

        fn press(app: &mut Island, key: Key, code: Code, modifiers: Modifiers) {
            let id = app.app_window.unwrap();
            let input = RecordInput::Press(key, Physical::Code(code), modifiers);
            let _ = app.update(Message::RecordKey(id, input));
        }

        fn letter(app: &mut Island, c: &str, code: Code, modifiers: Modifiers) {
            press(app, Key::Character(c.into()), code, modifiers);
        }

        fn named(app: &mut Island, named: Named, code: Code, modifiers: Modifiers) {
            press(app, Key::Named(named), code, modifiers);
        }

        fn saved_shortcuts(app: &Island) -> Vec<(String, String)> {
            app.jobs
                .iter()
                .filter_map(|job| match job {
                    jobs::Job::Save { config, .. } => {
                        Some((config.shortcut.clone(), config.ask_shortcut.clone()))
                    }
                    _ => None,
                })
                .collect()
        }

        #[test]
        fn enter_saves_the_recorded_combination() {
            let mut app = recording_app();
            let _ = app.update(Message::RecordShortcut(ShortcutSlot::Toggle));
            assert_eq!(app.recording.as_ref().unwrap().label(), "Press keys…");
            named(
                &mut app,
                Named::Control,
                Code::ControlLeft,
                Modifiers::empty(),
            );
            assert_eq!(app.recording.as_ref().unwrap().label(), "Ctrl+…");
            letter(
                &mut app,
                "K",
                Code::KeyK,
                Modifiers::CTRL | Modifiers::SHIFT,
            );
            assert_eq!(
                app.recording.as_ref().unwrap().captured.as_deref(),
                Some("Ctrl+Shift+K")
            );
            // Nothing is saved until recording stops.
            assert_eq!(app.config.shortcut, "Ctrl+Alt+B");
            assert!(saved_shortcuts(&app).is_empty());
            named(&mut app, Named::Enter, Code::Enter, Modifiers::empty());
            assert!(app.recording.is_none());
            assert_eq!(app.config.shortcut, "Ctrl+Shift+K");
            assert_eq!(app.draft_config.shortcut, "Ctrl+Shift+K");
            assert_eq!(
                saved_shortcuts(&app),
                [("Ctrl+Shift+K".into(), "Ctrl+Alt+Shift+A".into())]
            );
        }

        #[test]
        fn escape_saves_and_is_never_part_of_the_shortcut() {
            let mut app = recording_app();
            let _ = app.update(Message::RecordShortcut(ShortcutSlot::Ask));
            letter(&mut app, "7", Code::Digit7, Modifiers::ALT);
            // Escape with a modifier held still stops: it never becomes Alt+Escape.
            named(&mut app, Named::Escape, Code::Escape, Modifiers::ALT);
            assert!(app.recording.is_none());
            assert_eq!(app.config.ask_shortcut, "Alt+7");
            assert_eq!(app.config.shortcut, "Ctrl+Alt+B");
            assert_eq!(
                saved_shortcuts(&app),
                [("Ctrl+Alt+B".into(), "Alt+7".into())]
            );
        }

        #[test]
        fn stopping_with_nothing_new_saves_nothing() {
            let mut app = recording_app();
            let _ = app.update(Message::RecordShortcut(ShortcutSlot::Toggle));
            named(&mut app, Named::Escape, Code::Escape, Modifiers::empty());
            assert!(app.recording.is_none());
            let _ = app.update(Message::RecordShortcut(ShortcutSlot::Toggle));
            letter(&mut app, "b", Code::KeyB, Modifiers::CTRL | Modifiers::ALT);
            // Done (the button) stops it the same way Enter does.
            let _ = app.update(Message::RecordShortcut(ShortcutSlot::Toggle));
            assert!(app.recording.is_none());
            assert_eq!(app.config.shortcut, "Ctrl+Alt+B");
            assert!(saved_shortcuts(&app).is_empty());
        }

        #[test]
        fn a_key_without_ctrl_alt_or_super_is_refused() {
            let mut app = recording_app();
            let _ = app.update(Message::RecordShortcut(ShortcutSlot::Toggle));
            letter(&mut app, "b", Code::KeyB, Modifiers::empty());
            letter(&mut app, "B", Code::KeyB, Modifiers::SHIFT);
            assert_eq!(app.status, "Hold Ctrl, Alt or Super with the key.");
            assert_eq!(app.recording.as_ref().unwrap().captured, None);
            named(&mut app, Named::Enter, Code::Enter, Modifiers::empty());
            assert_eq!(app.config.shortcut, "Ctrl+Alt+B");
            assert!(saved_shortcuts(&app).is_empty());
        }

        #[test]
        fn the_other_shortcuts_combination_shows_the_save_error_and_is_not_saved() {
            let mut app = recording_app();
            let _ = app.update(Message::RecordShortcut(ShortcutSlot::Toggle));
            let all = Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT;
            letter(&mut app, "A", Code::KeyA, all);
            named(&mut app, Named::Enter, Code::Enter, Modifiers::empty());
            assert!(app.recording.is_none());
            assert_eq!(app.status, "The two shortcuts need to be different.");
            assert_eq!(app.config.shortcut, "Ctrl+Alt+B");
            assert_eq!(app.draft_config.shortcut, "Ctrl+Alt+B");
            assert!(saved_shortcuts(&app).is_empty());
        }

        #[test]
        fn keys_elsewhere_are_ignored_and_leaving_the_page_cancels() {
            let mut app = recording_app();
            let _ = app.update(Message::RecordShortcut(ShortcutSlot::Toggle));
            // A key press in the notch is not the app window's.
            let notch = app.window.unwrap();
            let input = RecordInput::Press(
                Key::Character("j".into()),
                Physical::Code(Code::KeyJ),
                Modifiers::CTRL,
            );
            let _ = app.update(Message::RecordKey(notch, input));
            assert_eq!(app.recording.as_ref().unwrap().captured, None);
            letter(&mut app, "j", Code::KeyJ, Modifiers::CTRL);
            let _ = app.update(Message::ShowPage(AppPage::About));
            assert!(app.recording.is_none());
            assert_eq!(app.config.shortcut, "Ctrl+Alt+B");
            assert!(saved_shortcuts(&app).is_empty());
        }

        #[test]
        fn key_names_match_what_the_shortcut_parser_reads() {
            use dashboard::{RecordedKey, record_key};
            let combo =
                |key: Key, code, modifiers| match record_key(&key, Physical::Code(code), modifiers)
                {
                    RecordedKey::Combo(shortcut) => shortcut,
                    other => panic!("{other:?}"),
                };
            let f5 = Key::Named(Named::F5);
            assert_eq!(combo(f5, Code::F5, Modifiers::LOGO), "Super+F5");
            let space = Key::Named(Named::Space);
            assert_eq!(combo(space, Code::Space, Modifiers::ALT), "Alt+Space");
            // The physical key names it: AZERTY's A sits where QWERTY has Q.
            let a = Key::Character("a".into());
            assert_eq!(combo(a, Code::KeyQ, Modifiers::CTRL), "Ctrl+Q");
            let slash = Key::Character("/".into());
            let ctrl_shift = Modifiers::CTRL | Modifiers::SHIFT;
            assert_eq!(combo(slash, Code::Slash, ctrl_shift), "Ctrl+Shift+Slash");
            assert_eq!(
                record_key(
                    &Key::Named(Named::Super),
                    Physical::Code(Code::SuperLeft),
                    Modifiers::CTRL
                ),
                RecordedKey::Held("Ctrl+Super".into())
            );
            assert!(matches!(
                record_key(
                    &Key::Unidentified,
                    Physical::Unidentified(NativeCode::Unidentified),
                    Modifiers::CTRL
                ),
                RecordedKey::Invalid(_)
            ));
        }
    }
}
