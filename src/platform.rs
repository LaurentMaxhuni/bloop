#[cfg(any(target_os = "linux", test))]
pub mod linux;

use bloop::config::NotchPosition;
use iced::{Point, Size, futures::SinkExt};

pub fn show_fatal(message: &str) {
    tracing::error!("Startup failed: {message}");
    #[cfg(windows)]
    {
        use windows::{
            Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
            core::PCWSTR,
        };
        let message: Vec<u16> = format!(
            "bloop could not start. A DirectX 12-capable graphics driver is required.\n\n{message}"
        )
        .encode_utf16()
        .chain(Some(0))
        .collect();
        let title: Vec<u16> = "bloop â€” startup error"
            .encode_utf16()
            .chain(Some(0))
            .collect();
        // SAFETY: UTF-16 strings remain alive and NUL-terminated throughout the modal call.
        unsafe {
            let _ = MessageBoxW(
                None,
                PCWSTR(message.as_ptr()),
                PCWSTR(title.as_ptr()),
                MB_OK | MB_ICONERROR,
            );
        }
    }
    #[cfg(target_os = "linux")]
    linux::portal::show_fatal(message);
    #[cfg(not(any(windows, target_os = "linux")))]
    eprintln!("bloop could not start: {message}");
}

#[derive(Debug, Clone)]
pub enum Event {
    Ready(Controller),
    Toggle,
    Ask,
    /// A dictation shortcut went down (`pressed`) or up. `prompt` picks bloop's prompt as the
    /// target instead of the app in front.
    #[cfg_attr(not(windows), allow(dead_code))]
    Dictate {
        prompt: bool,
        pressed: bool,
    },
    /// What's playing and the volume changed (Windows).
    #[cfg_attr(not(windows), allow(dead_code))]
    Media(NowPlaying),
    Settings,
    Quit,
    Warning(String),
    ShortcutApplied,
    /// Linux Wayland: the desktop manages the shortcuts; `(id, key combination)` as reported.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    ShortcutsManagedBySystem(Vec<(String, String)>),
    /// A lasting note about this desktop (e.g. no tray), shown on the Shortcut & startup page.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Note(String),
}

#[derive(Debug, Clone)]
pub struct Controller {
    #[cfg(windows)]
    sender: std::sync::mpsc::Sender<Command>,
    #[cfg(windows)]
    thread_id: u32,
    #[cfg(windows)]
    media: Option<std::sync::mpsc::Sender<MediaSignal>>,
    #[cfg(target_os = "linux")]
    linux: tokio::sync::mpsc::UnboundedSender<linux::shortcuts::Command>,
}

#[cfg(windows)]
#[derive(Default)]
struct ThreadState {
    stopping: std::sync::atomic::AtomicBool,
    id: std::sync::atomic::AtomicU32,
}

#[cfg(windows)]
enum Command {
    Shortcut(String),
    AskShortcut(String),
    /// Dictation shortcuts: type into the app in front, and into bloop's prompt.
    Dictate(String, String),
}

impl Controller {
    /// Empty disables the clipboard shortcut. The UI wires this up separately.
    #[allow(dead_code)]
    pub fn ask_shortcut(&self, value: String) {
        #[cfg(windows)]
        self.send(Command::AskShortcut(value));
        #[cfg(target_os = "linux")]
        let _ = self
            .linux
            .send(linux::shortcuts::Command::AskShortcut(value));
        #[cfg(not(any(windows, target_os = "linux")))]
        let _ = value;
    }

    /// Dictation shortcuts (empty disables). Windows only for now.
    pub fn dictate_shortcuts(&self, typing: String, prompt: String) {
        #[cfg(windows)]
        self.send(Command::Dictate(typing, prompt));
        #[cfg(not(windows))]
        let _ = (typing, prompt);
    }

    /// Media keys and volume for the notch's now-playing row. Windows only for now.
    pub fn media(&self, control: MediaControl) {
        #[cfg(windows)]
        if let Some(media) = &self.media {
            let _ = media.send(MediaSignal::Control(control));
        }
        #[cfg(not(windows))]
        let _ = control;
    }

    pub fn shortcut(&self, value: String) {
        #[cfg(windows)]
        self.send(Command::Shortcut(value));
        #[cfg(target_os = "linux")]
        let _ = self.linux.send(linux::shortcuts::Command::Shortcut(value));
        #[cfg(not(any(windows, target_os = "linux")))]
        let _ = value;
    }

    #[cfg(windows)]
    fn send(&self, command: Command) {
        use windows::Win32::{
            Foundation::{LPARAM, WPARAM},
            UI::WindowsAndMessaging::PostThreadMessageW,
        };
        if self.sender.send(command).is_ok() {
            // SAFETY: ID belongs to our thread; its message queue exists before Ready is sent.
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WAKE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

pub fn validate_shortcut(value: &str) -> Result<(), String> {
    #[cfg(any(windows, target_os = "linux"))]
    {
        value
            .parse::<global_hotkey::hotkey::HotKey>()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = value;
        Ok(())
    }
}

/// Show a native Markdown Save dialog. Call from a blocking worker, not Iced's
/// event loop. No borrowed HWND or COM apartment is needed; all buffers are local.
/// Only selects a path: the caller is responsible for writing the transcript.
#[allow(dead_code)] // UI integration is owned by the companion branch.
pub fn save_file_dialog(suggested_name: &str) -> Result<Option<std::path::PathBuf>, String> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        use windows::{
            Win32::UI::Controls::Dialogs::{
                CommDlgExtendedError, GetSaveFileNameW, OFN_EXPLORER, OFN_NOCHANGEDIR,
                OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
            },
            core::{PCWSTR, PWSTR, w},
        };
        let suggested = wide(&bloop::export::file_name(suggested_name));
        let mut path = vec![0u16; 32_768];
        path[..suggested.len()].copy_from_slice(&suggested);
        let filter: Vec<u16> = "Markdown (*.md)\0*.md\0\0".encode_utf16().collect();
        let mut dialog = OPENFILENAMEW {
            lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
            lpstrFilter: PCWSTR(filter.as_ptr()),
            nFilterIndex: 1,
            lpstrFile: PWSTR(path.as_mut_ptr()),
            nMaxFile: path.len() as u32,
            lpstrTitle: w!("Export chat as Markdown"),
            lpstrDefExt: w!("md"),
            Flags: OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST,
            ..Default::default()
        };
        // SAFETY: dialog's size is correct; writable path and double-NUL filter
        // buffers stay alive for this synchronous call, with no hooks or owner HWND.
        if unsafe { GetSaveFileNameW(&mut dialog).as_bool() } {
            let length = path
                .iter()
                .position(|c| *c == 0)
                .ok_or("Windows returned an unterminated save path.")?;
            return Ok(Some(std::ffi::OsString::from_wide(&path[..length]).into()));
        }
        // SAFETY: reads this calling thread's dialog error immediately after failure.
        let error = unsafe { CommDlgExtendedError() }.0;
        if error == 0 {
            Ok(None)
        } else {
            Err(format!(
                "Could not open the Save dialog (Windows dialog error 0x{error:04X})."
            ))
        }
    }
    #[cfg(target_os = "linux")]
    {
        linux::portal::save_file_dialog(suggested_name)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = suggested_name;
        Err("The Save dialog is only available on Windows.".into())
    }
}

pub fn events() -> impl iced::futures::Stream<Item = Event> {
    iced::stream::channel(16, async |mut output| {
        #[cfg(windows)]
        {
            let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
            let (commands, inbox) = std::sync::mpsc::channel();
            let worker_sender = sender.clone();
            let state = std::sync::Arc::new(ThreadState::default());
            let worker_state = state.clone();
            let thread = std::thread::spawn(move || {
                if let Err(error) = run(worker_sender.clone(), commands, inbox, worker_state) {
                    let _ = worker_sender.send(Event::Warning(error));
                }
            });
            // Receiver owns thread lifetime; aborting subscription requests shutdown.
            struct Guard {
                state: std::sync::Arc<ThreadState>,
                thread: Option<std::thread::JoinHandle<()>>,
            }
            impl Drop for Guard {
                fn drop(&mut self) {
                    use std::sync::atomic::Ordering;
                    self.state.stopping.store(true, Ordering::Release);
                    let id = self.state.id.load(Ordering::Acquire);
                    if id != 0 {
                        use windows::Win32::{
                            Foundation::{LPARAM, WPARAM},
                            UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT},
                        };
                        // SAFETY: ID is published only after our worker creates its message queue.
                        unsafe {
                            let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0));
                        }
                    }
                    if let Some(thread) = self.thread.take() {
                        let _ = thread.join();
                    }
                }
            }
            let _guard = Guard {
                state,
                thread: Some(thread),
            };
            drop(sender);
            while let Some(event) = receiver.recv().await {
                if output.send(event).await.is_err() {
                    break;
                }
            }
        }
        #[cfg(target_os = "linux")]
        {
            let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
            let (commands, inbox) = tokio::sync::mpsc::unbounded_channel();
            let _ = sender.send(Event::Ready(Controller { linux: commands }));
            if linux::session() == linux::Session::WaylandOnly {
                let _ = sender.send(Event::Note(
                    "Install XWayland for the notch to stay on top.".into(),
                ));
            }
            // Stop both when the subscription ends.
            struct Abort(Vec<tokio::task::JoinHandle<()>>);
            impl Drop for Abort {
                fn drop(&mut self) {
                    self.0.iter().for_each(tokio::task::JoinHandle::abort);
                }
            }
            let _tasks = Abort(vec![
                tokio::spawn(linux::portal::watch_settings()),
                tokio::spawn(linux::tray::run(sender.clone())),
                tokio::spawn(linux::shortcuts::run(sender, inbox)),
            ]);
            while let Some(event) = receiver.recv().await {
                if output.send(event).await.is_err() {
                    break;
                }
            }
            std::future::pending::<()>().await;
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = &mut output;
            std::future::pending::<()>().await;
        }
    })
}

#[cfg(windows)]
const WAKE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 42;

#[cfg(any(windows, target_os = "linux"))]
#[derive(Default)]
/// Slots: 0 toggle, 1 ask about clipboard, 2 dictate into the app in front, 3 dictate into
/// bloop's prompt. Only slot 0 is required.
pub(crate) struct Shortcuts([Option<global_hotkey::hotkey::HotKey>; 4]);

#[cfg(any(windows, target_os = "linux"))]
impl Shortcuts {
    pub(crate) fn event(&self, id: u32) -> Option<Event> {
        if self.0[0].is_some_and(|key| key.id() == id) {
            Some(Event::Toggle)
        } else if self.0[1].is_some_and(|key| key.id() == id) {
            Some(Event::Ask)
        } else {
            None
        }
    }

    /// Dictation shortcuts report both press and release (hold to talk).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn dictation_event(&self, id: u32, pressed: bool) -> Option<Event> {
        (2..4)
            .find(|&slot| self.0[slot].is_some_and(|key| key.id() == id))
            .map(|slot| Event::Dictate {
                prompt: slot == 3,
                pressed,
            })
    }

    pub(crate) fn apply(
        &mut self,
        slot: usize,
        value: &str,
        mut register: impl FnMut(bool, global_hotkey::hotkey::HotKey) -> Result<(), String>,
    ) -> Result<(), String> {
        let next = if slot > 0 && value.is_empty() {
            None
        } else {
            validate_shortcut(value)?;
            Some(
                value
                    .parse::<global_hotkey::hotkey::HotKey>()
                    .map_err(|e| e.to_string())?,
            )
        };
        if next == self.0[slot] {
            return Ok(());
        }
        if next.is_some() && (0..self.0.len()).any(|other| other != slot && self.0[other] == next) {
            return Err("This key combination is already used by another bloop shortcut.".into());
        }
        if let Some(key) = next {
            register(true, key)?;
        }
        if let Some(old) = self.0[slot]
            && let Err(error) = register(false, old)
        {
            if let Some(key) = next {
                let _ = register(false, key);
            }
            return Err(error);
        }
        self.0[slot] = next;
        Ok(())
    }
}

#[cfg(windows)]
fn run(
    sender: tokio::sync::mpsc::UnboundedSender<Event>,
    commands: std::sync::mpsc::Sender<Command>,
    inbox: std::sync::mpsc::Receiver<Command>,
    state: std::sync::Arc<ThreadState>,
) -> Result<(), String> {
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
    use tray_icon::{
        MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent,
        menu::{Menu, MenuEvent, MenuItem},
    };
    use windows::Win32::{
        System::Threading::GetCurrentThreadId,
        UI::WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, TranslateMessage,
        },
    };

    let mut msg = MSG::default();
    // SAFETY: valid stack MSG; PeekMessage creates this worker's message queue.
    unsafe {
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
    }
    // SAFETY: returns the calling thread's ID without taking pointers.
    let thread_id = unsafe { GetCurrentThreadId() };
    state
        .id
        .store(thread_id, std::sync::atomic::Ordering::Release);
    if state.stopping.load(std::sync::atomic::Ordering::Acquire) {
        return Ok(());
    }
    let controller = Controller {
        sender: commands,
        thread_id,
        media: spawn_media(sender.clone()),
    };
    sender
        .send(Event::Ready(controller))
        .map_err(|e| e.to_string())?;
    let manager = GlobalHotKeyManager::new().map_err(|e| e.to_string())?;
    let hotkey_sender = sender.clone();
    let shortcuts = std::sync::Arc::new(std::sync::Mutex::new(Shortcuts::default()));
    let hotkey_shortcuts = shortcuts.clone();
    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        let pressed = event.state == HotKeyState::Pressed;
        let shortcuts = hotkey_shortcuts.lock().unwrap();
        let action = if pressed {
            shortcuts.event(event.id)
        } else {
            None
        }
        .or_else(|| shortcuts.dictation_event(event.id, pressed));
        drop(shortcuts);
        if let Some(action) = action {
            let _ = hotkey_sender.send(action);
        }
    }));
    let menu = Menu::new();
    let toggle = MenuItem::new("Show / collapse bloop", true, None);
    let settings = MenuItem::new("Settings", true, None);
    let quit = MenuItem::new("Quit bloop", true, None);
    menu.append_items(&[&toggle, &settings, &quit])
        .map_err(|e| e.to_string())?;
    let toggle_id = toggle.id().clone();
    let settings_id = settings.id().clone();
    let quit_id = quit.id().clone();
    let menu_sender = sender.clone();
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        let action = if event.id == toggle_id {
            Event::Toggle
        } else if event.id == settings_id {
            Event::Settings
        } else if event.id == quit_id {
            Event::Quit
        } else {
            return;
        };
        let _ = menu_sender.send(action);
    }));
    let tray_sender = sender.clone();
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        if matches!(
            event,
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
        ) {
            let _ = tray_sender.send(Event::Toggle);
        }
    }));
    let mut rgba = Vec::with_capacity(32 * 32 * 4);
    for y in 0..32_i32 {
        for x in 0..32_i32 {
            let inside = (x - 16).pow(2) + (y - 16).pow(2) < 14 * 14;
            let eye = (x == 12 || x == 20) && (12..=18).contains(&y);
            rgba.extend_from_slice(if eye {
                &[20, 25, 23, 255]
            } else if inside {
                &[190, 239, 159, 255]
            } else {
                &[0, 0, 0, 0]
            });
        }
    }
    let icon = tray_icon::Icon::from_rgba(rgba, 32, 32).map_err(|e| e.to_string())?;
    let _tray = TrayIconBuilder::new()
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip("bloop Â· your local AI notch")
        .build()
        .map_err(|e| e.to_string())?;
    loop {
        if state.stopping.load(std::sync::atomic::Ordering::Acquire) {
            return Ok(());
        }
        // SAFETY: valid MSG storage, no HWND filter; blocks without CPU polling.
        let result = unsafe { GetMessageW(&mut msg, None, 0, 0).0 };
        if result == -1 {
            return Err("Windows desktop message loop failed.".into());
        }
        if result == 0 {
            break;
        }
        if msg.message == WAKE {
            for command in inbox.try_iter().flat_map(|command| match command {
                Command::Shortcut(value) => vec![(0, value, "Global shortcut")],
                Command::AskShortcut(value) => vec![(1, value, "Ask about clipboard shortcut")],
                Command::Dictate(typing, prompt) => vec![
                    (2, typing, "Dictation shortcut"),
                    (3, prompt, "Dictate-to-bloop shortcut"),
                ],
            }) {
                let (slot, value, label) = command;
                let result = shortcuts.lock().unwrap().apply(slot, &value, |add, key| {
                    if add {
                        manager.register(key)
                    } else {
                        manager.unregister(key)
                    }
                    .map_err(|e| e.to_string())
                });
                let _ = sender.send(match result {
                    Ok(()) => Event::ShortcutApplied,
                    Err(error) => Event::Warning(format!("{label} unavailable: {error}")),
                });
            }
        } else {
            // SAFETY: MSG was initialized by a successful GetMessageW on this thread.
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    Ok(())
}

/// Clips the window to `outline` (logical units). wgpu's DX12 HWND swapchain is
/// opaque, so a window region is what makes the area outside the notch see-through.
pub fn shape(window: &dyn iced::window::Window, outline: &[(f32, f32)]) {
    #[cfg(windows)]
    {
        use iced::window::raw_window_handle::RawWindowHandle;
        use windows::Win32::{
            Foundation::{HWND, POINT},
            Graphics::Gdi::{CreatePolygonRgn, DeleteObject, SetWindowRgn, WINDING},
            UI::HiDpi::GetDpiForWindow,
        };
        let Ok(handle) = window.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let hwnd = HWND(handle.hwnd.get() as *mut _);
        // SAFETY: hwnd comes from the live window that owns this callback.
        let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0;
        let points: Vec<POINT> = outline
            .iter()
            .map(|&(x, y)| POINT {
                x: (x * scale).round() as i32,
                y: (y * scale).round() as i32,
            })
            .collect();
        // SAFETY: the slice is a valid, initialized POINT array for the call's duration.
        let region = unsafe { CreatePolygonRgn(&points, WINDING) };
        if region.is_invalid() {
            return;
        }
        // SAFETY: on success the system takes ownership of the region; on failure we free it.
        if unsafe { SetWindowRgn(hwnd, Some(region), true) } == 0 {
            // SAFETY: the region was not adopted by the window, so it is still ours.
            let _ = unsafe { DeleteObject(region.into()) };
        }
    }
    #[cfg(target_os = "linux")]
    linux::x11::shape(window, outline);
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (window, outline);
    }
}

/// Clips the window to the union of `outlines` (logical units), like `shape` for several
/// separate pieces (the voice overlay's badge and bubble).
pub fn shape_many(window: &dyn iced::window::Window, outlines: &[Vec<(f32, f32)>]) {
    #[cfg(windows)]
    {
        use windows::Win32::{
            Foundation::POINT,
            Graphics::Gdi::{
                CombineRgn, CreatePolygonRgn, DeleteObject, RGN_OR, SetWindowRgn, WINDING,
            },
            UI::HiDpi::GetDpiForWindow,
        };
        let Some(hwnd) = hwnd_of(window) else {
            return;
        };
        // SAFETY: hwnd is a live window of this process.
        let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0;
        let mut region = None;
        for outline in outlines {
            let points: Vec<POINT> = outline
                .iter()
                .map(|&(x, y)| POINT {
                    x: (x * scale).round() as i32,
                    y: (y * scale).round() as i32,
                })
                .collect();
            // SAFETY: the slice is a valid, initialized POINT array for the call's duration.
            let piece = unsafe { CreatePolygonRgn(&points, WINDING) };
            if piece.is_invalid() {
                continue;
            }
            match region {
                None => region = Some(piece),
                Some(all) => {
                    // SAFETY: both regions are ours and valid; `all` receives the union.
                    unsafe { CombineRgn(Some(all), Some(all), Some(piece), RGN_OR) };
                    // SAFETY: `piece` is ours and no longer needed.
                    let _ = unsafe { DeleteObject(piece.into()) };
                }
            }
        }
        let Some(region) = region else {
            return;
        };
        // SAFETY: on success the system takes ownership of the region; on failure we free it.
        if unsafe { SetWindowRgn(hwnd, Some(region), true) } == 0 {
            // SAFETY: the region was not adopted by the window, so it is still ours.
            let _ = unsafe { DeleteObject(region.into()) };
        }
    }
    #[cfg(not(windows))]
    if let Some(first) = outlines.first() {
        shape(window, first);
    }
}

/// Linux: how this copy takes an update (replace its AppImage, or only link to the release).
#[cfg(target_os = "linux")]
fn linux_install_mode() -> bloop::linux_update::InstallMode {
    let appimage = std::env::var_os("APPIMAGE")
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from);
    let writable = appimage
        .as_deref()
        .and_then(std::path::Path::parent)
        .and_then(|dir| std::ffi::CString::new(dir.as_os_str().as_encoded_bytes()).ok())
        // SAFETY: access only reads the NUL-terminated path for the duration of the call.
        .is_some_and(|dir| unsafe { libc::access(dir.as_ptr(), libc::W_OK) } == 0);
    bloop::linux_update::install_mode(appimage.as_deref(), writable)
}

/// False when this copy can only point at the release page (Linux, not run as a writable
/// AppImage). Windows always installs updates itself.
pub fn can_self_update() -> bool {
    #[cfg(target_os = "linux")]
    {
        matches!(
            linux_install_mode(),
            bloop::linux_update::InstallMode::Replace { .. }
        )
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

/// Linux: marks the still-hidden notch as a utility window kept out of the taskbar and pager.
/// Other platforms set this up through the window settings.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn prepare_notch(window: &dyn iced::window::Window) {
    #[cfg(target_os = "linux")]
    linux::x11::prepare_notch(window);
    #[cfg(not(target_os = "linux"))]
    let _ = window;
}

/// Opens a link from a reply in the default browser. Only web and mail links: a reply
/// must not be able to launch files, programs or other URI handlers.
pub fn open_url(url: &str) -> Result<(), String> {
    let lower = url.trim().to_ascii_lowercase();
    if !["https://", "http://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
        || url.chars().any(char::is_control)
    {
        return Err(format!("bloop only opens web links: {url}"));
    }
    #[cfg(windows)]
    {
        use windows::{
            Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
            core::{HSTRING, w},
        };
        let target = HSTRING::from(url.trim());
        // SAFETY: every string is a live, NUL-terminated wide string for the whole call.
        let result = unsafe { ShellExecuteW(None, w!("open"), &target, None, None, SW_SHOWNORMAL) };
        // ShellExecute reports success as a value greater than 32.
        if result.0 as usize <= 32 {
            return Err("Couldn't open the link.".into());
        }
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        linux::portal::open_url(url.trim())
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Err("Opening links isn't supported on this platform yet.".into())
    }
}

/// The local clock's offset from UTC in seconds right now (east positive), including
/// daylight saving. Errors count as UTC.
pub fn utc_offset_secs() -> i64 {
    #[cfg(windows)]
    {
        use windows::Win32::System::Time::{
            GetTimeZoneInformation, TIME_ZONE_ID_INVALID, TIME_ZONE_INFORMATION,
        };
        let mut info = TIME_ZONE_INFORMATION::default();
        // SAFETY: `info` is a valid, writable TIME_ZONE_INFORMATION for the call's duration.
        let id = unsafe { GetTimeZoneInformation(&mut info) };
        if id == TIME_ZONE_ID_INVALID {
            return 0;
        }
        // 2 is TIME_ZONE_ID_DAYLIGHT.
        let extra = if id == 2 {
            info.DaylightBias
        } else {
            info.StandardBias
        };
        -i64::from(info.Bias + extra) * 60
    }
    #[cfg(target_os = "linux")]
    {
        // SAFETY: `time` with a null pointer only returns the time; `localtime_r` writes
        // into the `tm` we own and reads `now`, both valid for the call.
        unsafe {
            let now = libc::time(std::ptr::null_mut());
            let mut tm: libc::tm = std::mem::zeroed();
            if libc::localtime_r(&now, &mut tm).is_null() {
                0
            } else {
                tm.tm_gmtoff
            }
        }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        0
    }
}

/// True while a fullscreen app, presentation, or the lock screen should hide the notch.
/// Errors count as "not fullscreen" so the notch is never stranded.
pub fn fullscreen_active() -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Shell::{
            QUNS_BUSY, QUNS_NOT_PRESENT, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
            SHQueryUserNotificationState,
        };
        // SAFETY: takes no pointers from us; the wrapper owns its out-parameter.
        unsafe { SHQueryUserNotificationState() }.is_ok_and(|state| {
            [
                QUNS_BUSY,
                QUNS_NOT_PRESENT,
                QUNS_PRESENTATION_MODE,
                QUNS_RUNNING_D3D_FULL_SCREEN,
            ]
            .contains(&state)
        })
    }
    #[cfg(target_os = "linux")]
    {
        linux::x11::fullscreen_active()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        false
    }
}

/// Primary monitor work area; physical coordinates converted to logical units.
/// Gap between a left/right notch and the edge of the screen.
pub const EDGE_INSET: f32 = 24.0;

#[derive(Debug, Clone, Copy)]
pub enum Target {
    Current,
    Active,
}

#[cfg(any(windows, target_os = "linux", test))]
#[derive(Debug, PartialEq, Eq)]
struct PhysicalRect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

#[cfg(any(windows, target_os = "linux", test))]
fn physical_rect(
    area: [i32; 4],
    scale: f32,
    canvas: Size,
    position: NotchPosition,
) -> PhysicalRect {
    let [left, top, right, _bottom] = area;
    let width = (canvas.width * scale).round() as i32;
    let height = (canvas.height * scale).round() as i32;
    let inset = (EDGE_INSET * scale).round() as i32;
    let x = match position {
        NotchPosition::Centre => left + (right - left - width) / 2,
        NotchPosition::Left => left + inset,
        NotchPosition::Right => right - inset - width,
    };
    PhysicalRect {
        x,
        y: top,
        width,
        height,
    }
}

#[cfg(windows)]
fn target_monitor(
    hwnd: windows::Win32::Foundation::HWND,
    target: Target,
) -> windows::Win32::Graphics::Gdi::HMONITOR {
    use windows::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{
            MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint, MonitorFromWindow,
        },
        UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId},
    };
    // SAFETY: live callback HWND; other handles are queried from Windows. All output
    // pointers refer to initialized stack storage. No handle ownership is transferred.
    unsafe {
        if matches!(target, Target::Current) {
            return MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
        }
        let foreground = GetForegroundWindow();
        let mut process = 0;
        if !foreground.is_invalid()
            && GetWindowThreadProcessId(foreground, Some(&mut process)) != 0
            && process != std::process::id()
        {
            let monitor = MonitorFromWindow(foreground, MONITOR_DEFAULTTONULL);
            if !monitor.is_invalid() {
                return monitor;
            }
        }
        let mut cursor = POINT::default();
        if GetCursorPos(&mut cursor).is_ok() {
            return MonitorFromPoint(cursor, MONITOR_DEFAULTTOPRIMARY);
        }
        MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY)
    }
}

/// Cuts the window's height to the work area (`[left, top, right, bottom]`, physical) so
/// the open panel never runs under the taskbar or off a short screen, and returns the work
/// area's height in logical units.
#[cfg(any(windows, test))]
fn fit_to_work_area(rect: &mut PhysicalRect, area: [i32; 4], scale: f32) -> Option<f32> {
    // From the window's own top, so it holds wherever along the area the window starts.
    let available = area[3] - rect.y;
    if available <= 0 || !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    rect.height = rect.height.min(available);
    Some(available as f32 / scale)
}

/// Place the undecorated notch in physical desktop pixels, on the window thread. Returns
/// the logical height of the work area it landed on, where the platform cuts the window
/// to it (Windows); `None` elsewhere.
pub fn place_on(
    window: &dyn iced::window::Window,
    canvas: Size,
    position: NotchPosition,
    target: Target,
) -> Option<f32> {
    #[cfg(windows)]
    {
        use iced::window::raw_window_handle::RawWindowHandle;
        use windows::Win32::{
            Foundation::HWND,
            Graphics::Gdi::{GetMonitorInfoW, MONITORINFO},
            UI::{
                HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
                WindowsAndMessaging::{SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos},
            },
        };
        let Ok(handle) = window.window_handle() else {
            return None;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return None;
        };
        let hwnd = HWND(handle.hwnd.get() as *mut _);
        let monitor = target_monitor(hwnd, target);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: monitor is selected by Windows; cbSize describes valid writable storage.
        if !unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
            return None;
        }
        let (mut xdpi, mut ydpi) = (96, 96);
        // SAFETY: valid monitor and output pointers; initialized DPI is retained on failure.
        let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut xdpi, &mut ydpi) };
        let area = info.rcWork;
        let area = [area.left, area.top, area.right, area.bottom];
        let scale = xdpi.max(96) as f32 / 96.0;
        let mut rect = physical_rect(area, scale, canvas, position);
        let work_height = fit_to_work_area(&mut rect, area, scale);
        // The first synchronous move lets winit handle WM_DPICHANGED (including its
        // suggested-rectangle resize). Reapply our exact rectangle after it returns.
        // No ASYNCWINDOWPOS: window::run executes on the owning event-loop thread.
        for _ in 0..2 {
            // SAFETY: HWND is borrowed from this live window callback. Pixel dimensions
            // are computed above; flags preserve activation and the existing Z order.
            if let Err(error) = unsafe {
                SetWindowPos(
                    hwnd,
                    None,
                    rect.x,
                    rect.y,
                    rect.width,
                    rect.height,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                )
            } {
                tracing::warn!("Could not place notch: {error}");
                // The window didn't move: the target's work area says nothing about it.
                return None;
            }
        }
        work_height
    }
    #[cfg(target_os = "linux")]
    {
        // The pointer is only fresh under XWayland while it is over an X11 window, so Wayland
        // sessions keep the notch on its current monitor.
        let use_pointer =
            matches!(target, Target::Active) && linux::session() == linux::Session::X11;
        linux::x11::place(window, canvas, position, use_pointer);
        None
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (window, canvas, position, target);
        None
    }
}

/// Centred top-of-screen origin for a window of `size` on the primary monitor.
pub fn primary_position(size: Size) -> Option<Point> {
    place(size, NotchPosition::Centre)
}

/// Origin for bloop's window of `size` along the top of the primary monitor's work area,
/// in logical units.
pub fn place(size: Size, position: NotchPosition) -> Option<Point> {
    #[cfg(windows)]
    {
        use windows::Win32::{
            Foundation::POINT,
            Graphics::Gdi::{
                GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
            },
            UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        };
        // SAFETY: no pointers; selects the primary monitor through the fallback flag.
        let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: cbSize matches the valid writable MONITORINFO allocation.
        if !unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
            return None;
        }
        let (mut xdpi, mut ydpi) = (96, 96);
        // SAFETY: valid monitor and output pointers; fallback remains 96 DPI on failure.
        let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut xdpi, &mut ydpi) };
        let scale = xdpi.max(96) as f32 / 96.0;
        let area = info.rcWork;
        let (left, right) = (area.left as f32 / scale, area.right as f32 / scale);
        let x = match position {
            NotchPosition::Centre => (left + right) / 2.0 - size.width / 2.0,
            NotchPosition::Left => left + EDGE_INSET,
            NotchPosition::Right => right - EDGE_INSET - size.width,
        };
        // Flush with the top edge so it reads as a notch.
        Some(Point::new(x, area.top as f32 / scale))
    }
    #[cfg(target_os = "linux")]
    {
        let ([left, top, right, _bottom], _) = linux::x11::primary_area()?;
        let x = match position {
            NotchPosition::Centre => (left + right) / 2.0 - size.width / 2.0,
            NotchPosition::Left => left + EDGE_INSET,
            NotchPosition::Right => right - EDGE_INSET - size.width,
        };
        Some(Point::new(x, top))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (size, position);
        None
    }
}

#[cfg(windows)]
fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

/// Return unused heap pages after Iced drops a window's renderer and widget cache.
#[cfg(windows)]
pub fn optimize_idle_heaps() {
    use windows::Win32::System::{
        Memory::{HeapOptimizeResources, HeapSetInformation},
        SystemServices::{
            HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
        },
    };
    let info = HEAP_OPTIMIZE_RESOURCES_INFORMATION {
        Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION,
        Flags: 0,
    };
    // SAFETY: None selects this process's heaps. The versioned parameter lives across the call.
    let result = unsafe {
        HeapSetInformation(
            None,
            HeapOptimizeResources,
            Some(std::ptr::from_ref(&info).cast()),
            std::mem::size_of_val(&info),
        )
    };
    if let Err(error) = result {
        tracing::debug!("Could not reclaim free heap pages: {error}");
    }
}

/// Holds the app-wide mutex the installer checks (`AppMutex=bloop-app`) and the
/// auto-reset event a second launch signals to ask this copy to open its window.
pub struct Instance {
    #[cfg(windows)]
    handle: windows::Win32::Foundation::HANDLE,
    #[cfg(windows)]
    open_event: Option<windows::Win32::Foundation::HANDLE>,
    /// The socket's folder, when this copy owns the instance socket.
    #[cfg(target_os = "linux")]
    socket_dir: Option<std::path::PathBuf>,
    /// The instance lock, held until this copy exits.
    #[cfg(target_os = "linux")]
    _lock: Option<std::fs::File>,
}

/// The instance socket's listener, handed to [`open_requests`].
#[cfg(target_os = "linux")]
static LISTENER: std::sync::Mutex<Option<std::os::unix::net::UnixListener>> =
    std::sync::Mutex::new(None);

#[cfg(target_os = "linux")]
fn linux_socket_dir() -> std::path::PathBuf {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    linux::instance::socket_dir(runtime.as_deref(), uid)
}

impl Drop for Instance {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(dir) = &self.socket_dir {
            linux::instance::remove(dir);
        }
        #[cfg(windows)]
        // SAFETY: both handles are ours (CreateMutexW / CreateEventW) and closed exactly once here.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.handle);
            if let Some(event) = self.open_event {
                let _ = windows::Win32::Foundation::CloseHandle(event);
            }
        }
    }
}

#[cfg(windows)]
const MUTEX_NAME: &str = r"Local\bloop-app";
#[cfg(windows)]
const OPEN_EVENT_NAME: &str = r"Local\bloop-open";

/// `None` when another bloop is already running in this session.
pub fn single_instance() -> Option<Instance> {
    #[cfg(windows)]
    {
        instance_named(MUTEX_NAME, OPEN_EVENT_NAME)
    }
    #[cfg(target_os = "linux")]
    {
        let dir = linux_socket_dir();
        match linux::instance::bind(&dir) {
            Ok(Some(owner)) => {
                if let Ok(mut slot) = LISTENER.lock() {
                    *slot = Some(owner.listener);
                }
                Some(Instance {
                    socket_dir: Some(dir),
                    _lock: Some(owner.lock),
                })
            }
            Ok(None) => None,
            Err(error) => {
                // Run anyway: a broken socket must not stop bloop from starting.
                tracing::warn!("single-instance socket unavailable: {error}");
                Some(Instance {
                    socket_dir: None,
                    _lock: None,
                })
            }
        }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Some(Instance {})
    }
}

/// Passes this launch's request to the running bloop (best effort). Windows always opens the
/// app window, as before.
pub fn signal_running_copy(request: bloop::launch::Request) {
    #[cfg(target_os = "linux")]
    if let Err(error) = linux::instance::send(&linux_socket_dir(), request) {
        tracing::warn!("could not reach the running copy: {error}");
    }
    #[cfg(not(target_os = "linux"))]
    let _ = request;
    #[cfg(windows)]
    {
        use windows::Win32::{
            System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent},
            UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow},
        };
        let name = wide(OPEN_EVENT_NAME);
        // SAFETY: the name is NUL-terminated UTF-16 that outlives the call.
        let event = unsafe {
            OpenEventW(
                EVENT_MODIFY_STATE,
                false,
                windows::core::PCWSTR(name.as_ptr()),
            )
        };
        let event = match event {
            Ok(event) => event,
            Err(error) => {
                tracing::warn!("could not open the running copy's event: {error}");
                return;
            }
        };
        // SAFETY: lets the running copy raise its window over whatever this launch had focus.
        if let Err(error) = unsafe { AllowSetForegroundWindow(ASFW_ANY) } {
            tracing::warn!("AllowSetForegroundWindow failed: {error}");
        }
        // SAFETY: event is a live handle opened above.
        if let Err(error) = unsafe { SetEvent(event) } {
            tracing::warn!("could not signal the running copy: {error}");
        }
        // SAFETY: we own this handle and do not use it again.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(event);
        }
    }
}

/// Yields `()` each time a second launch asks this copy to open its window.
pub fn open_requests() -> impl iced::futures::Stream<Item = bloop::launch::Request> {
    iced::stream::channel(4, async |mut output| {
        #[cfg(windows)]
        {
            let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
            std::thread::spawn(move || wait_for_open_requests(sender));
            while receiver.recv().await.is_some() {
                if output.send(bloop::launch::Request::Open).await.is_err() {
                    break;
                }
            }
        }
        #[cfg(target_os = "linux")]
        {
            let listener = LISTENER.lock().ok().and_then(|mut slot| slot.take());
            if let Some(listener) = listener {
                let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
                std::thread::spawn(move || {
                    for stream in listener.incoming().flatten() {
                        if let Some(request) = linux::instance::receive(stream)
                            && sender.send(request).is_err()
                        {
                            break;
                        }
                    }
                });
                while let Some(request) = receiver.recv().await {
                    if output.send(request).await.is_err() {
                        break;
                    }
                }
            }
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = &mut output;
        }
        iced::futures::future::pending::<()>().await;
    })
}

#[cfg(windows)]
fn wait_for_open_requests(sender: tokio::sync::mpsc::UnboundedSender<()>) {
    use windows::Win32::{
        Foundation::{CloseHandle, WAIT_OBJECT_0},
        System::Threading::{
            INFINITE, OpenEventW, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
        },
    };
    let name = wide(OPEN_EVENT_NAME);
    // SAFETY: the name is NUL-terminated UTF-16 that outlives the call.
    let event = unsafe {
        OpenEventW(
            SYNCHRONIZATION_SYNCHRONIZE,
            false,
            windows::core::PCWSTR(name.as_ptr()),
        )
    };
    let event = match event {
        Ok(event) => event,
        Err(error) => {
            tracing::warn!("could not listen for open requests: {error}");
            return;
        }
    };
    // SAFETY: event is a live handle owned by this thread until closed below.
    while unsafe { WaitForSingleObject(event, INFINITE) } == WAIT_OBJECT_0 {
        tracing::debug!("open request received");
        if sender.send(()).is_err() {
            break;
        }
    }
    // SAFETY: we own this handle and do not use it again.
    unsafe {
        let _ = CloseHandle(event);
    }
}

/// Sets the window's big and small icons from the exe's embedded resource (id 1).
pub fn apply_app_icon(window: &dyn iced::window::Window) {
    #[cfg(windows)]
    {
        use iced::window::raw_window_handle::RawWindowHandle;
        use windows::Win32::{
            Foundation::{HINSTANCE, HWND, LPARAM, WPARAM},
            System::LibraryLoader::GetModuleHandleW,
            UI::WindowsAndMessaging::{
                GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, LR_SHARED,
                LoadImageW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SendMessageW,
                WM_SETICON,
            },
        };
        let Ok(handle) = window.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let hwnd = HWND(handle.hwnd.get() as *mut _);
        // SAFETY: a null module name returns this exe's handle.
        let Ok(module) = (unsafe { GetModuleHandleW(None) }) else {
            return;
        };
        let instance = HINSTANCE(module.0);
        for (kind, width, height) in [
            (ICON_BIG, SM_CXICON, SM_CYICON),
            (ICON_SMALL, SM_CXSMICON, SM_CYSMICON),
        ] {
            // SAFETY: plain metric queries.
            let (width, height) = unsafe { (GetSystemMetrics(width), GetSystemMetrics(height)) };
            // SAFETY: resource id 1 is passed as MAKEINTRESOURCE (an integer in the pointer).
            // LR_SHARED: the system owns and caches the handle, so reopening the window
            // reuses it instead of leaking a new one each time.
            let icon = unsafe {
                LoadImageW(
                    Some(instance),
                    windows::core::PCWSTR(std::ptr::without_provenance::<u16>(1)),
                    IMAGE_ICON,
                    width,
                    height,
                    LR_DEFAULTCOLOR | LR_SHARED,
                )
            };
            if let Ok(icon) = icon {
                // SAFETY: hwnd belongs to the live window; the icon handle stays valid for the process.
                unsafe {
                    SendMessageW(
                        hwnd,
                        WM_SETICON,
                        Some(WPARAM(kind as usize)),
                        Some(LPARAM(icon.0 as isize)),
                    );
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = window;
    }
}

#[cfg(windows)]
fn instance_named(name: &str, event_name: &str) -> Option<Instance> {
    use windows::{
        Win32::{
            Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError},
            System::Threading::{CreateEventW, CreateMutexW},
        },
        core::PCWSTR,
    };
    let name = wide(name);
    // SAFETY: the name is NUL-terminated UTF-16 that outlives the call; no attributes.
    let handle = unsafe { CreateMutexW(None, false, PCWSTR(name.as_ptr())) }.ok()?;
    // SAFETY: reads this thread's last error right after CreateMutexW.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // SAFETY: we own this handle and do not use it again.
        unsafe {
            let _ = CloseHandle(handle);
        }
        return None;
    }
    let event_name = wide(event_name);
    // SAFETY: auto-reset, initially unsignalled; the name is NUL-terminated and outlives the call.
    let open_event = unsafe { CreateEventW(None, false, false, PCWSTR(event_name.as_ptr())) }
        .inspect_err(|error| tracing::warn!("could not create the open event: {error}"))
        .ok();
    Some(Instance { handle, open_event })
}

#[cfg(windows)]
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const RUN_VALUE: &str = "bloop";

/// Whether bloop starts when the user signs in (the HKCU Run value exists).
pub fn autostart() -> bool {
    #[cfg(windows)]
    {
        run_value(RUN_KEY).is_some()
    }
    #[cfg(target_os = "linux")]
    {
        linux::desktop::autostart()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        false
    }
}

pub fn set_autostart(enable: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        set_run_value(RUN_KEY, enable)
    }
    #[cfg(target_os = "linux")]
    {
        linux::desktop::set_autostart(enable)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = enable;
        Err("Start with Windows is only available on Windows.".into())
    }
}

/// The Run-key command: autostart launches quietly, without opening the app window.
#[cfg(any(windows, test))]
fn run_command(exe: &std::path::Path) -> String {
    format!("\"{}\" --background", exe.display())
}

/// Whether an existing Run value must be rewritten: only this exe's own pre-`--background`
/// entry (`"<exe>"`). Absent means autostart is off; a value naming another exe belongs to
/// another copy (the installed one, when this is a dev build) and is left alone, or every
/// copy launched once would take over sign-in and the installed copy would stop updating.
#[cfg(any(windows, test))]
fn needs_migration(current: Option<&str>, exe: &std::path::Path) -> bool {
    let legacy = format!("\"{}\"", exe.display());
    current.is_some_and(|value| value.trim().eq_ignore_ascii_case(&legacy))
}

/// Rewrites a Run value left by an older build (no `--background`) so sign-in starts quietly.
pub fn migrate_autostart() {
    #[cfg(windows)]
    if let Err(error) = migrate_run_value(RUN_KEY) {
        tracing::warn!("could not migrate the autostart entry: {error}");
    }
    #[cfg(target_os = "linux")]
    {
        linux::desktop::migrate_autostart();
        linux::desktop::ensure_launcher_entry();
    }
}

#[cfg(windows)]
fn migrate_run_value(key: &str) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if needs_migration(run_value(key).as_deref(), &exe) {
        set_run_value(key, true)?;
    }
    Ok(())
}

#[cfg(windows)]
fn run_value(key: &str) -> Option<String> {
    use windows::{
        Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW},
        core::PCWSTR,
    };
    let (key, name) = (wide(key), wide(RUN_VALUE));
    let mut buffer = vec![0u16; 1024];
    let mut bytes = (buffer.len() * 2) as u32;
    // SAFETY: strings are NUL-terminated; buffer and its byte size describe one live allocation.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status.is_err() {
        return None;
    }
    let len = (bytes as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buffer[..len]))
}

#[cfg(windows)]
fn set_run_value(key: &str, enable: bool) -> Result<(), String> {
    use windows::{
        Win32::{
            Foundation::ERROR_FILE_NOT_FOUND,
            System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW},
        },
        core::PCWSTR,
    };
    let (key, name) = (wide(key), wide(RUN_VALUE));
    let status = if enable {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let data = wide(&run_command(&exe));
        // SAFETY: strings are NUL-terminated; data pointer and byte length cover the same Vec.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                REG_SZ.0,
                Some(data.as_ptr().cast()),
                (data.len() * 2) as u32,
            )
        }
    } else {
        // SAFETY: strings are NUL-terminated and outlive the call.
        let status = unsafe {
            RegDeleteKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        status
    };
    status
        .ok()
        .map_err(|e| format!("Could not change start with Windows: {}", e.message()))
}

#[cfg(all(windows, test))]
fn delete_tree(key: &str) {
    use windows::{
        Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteTreeW},
        core::PCWSTR,
    };
    let key = wide(key);
    // SAFETY: NUL-terminated key under HKCU used only by tests.
    let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr())) };
}

/// True when Windows' "Animation effects" setting is off. Errors count as "animations on".
pub fn reduce_motion_system() -> bool {
    #[cfg(windows)]
    {
        use windows::{
            Win32::UI::WindowsAndMessaging::{
                SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
                SystemParametersInfoW,
            },
            core::BOOL,
        };
        let mut enabled = BOOL(1);
        // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL into the pointer we pass.
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&raw mut enabled).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        };
        ok.is_ok() && !enabled.as_bool()
    }
    #[cfg(target_os = "linux")]
    {
        linux::portal::reduce_motion_system()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        false
    }
}

/// True when Windows apps use the light theme. Errors count as dark.
pub fn light_theme_system() -> bool {
    #[cfg(windows)]
    {
        use windows::{
            Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
            core::w,
        };
        let mut value = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: static NUL-terminated strings; `value`/`size` describe one live u32.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                None,
                Some((&raw mut value).cast()),
                Some(&mut size),
            )
        };
        status.is_ok() && value == 1
    }
    #[cfg(target_os = "linux")]
    {
        linux::portal::light_theme_system()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        false
    }
}

/// Starts a downloaded installer silently; it waits for bloop to quit, installs, and opens
/// bloop again (`/RELAUNCH=1`). Previously chosen setup options are kept.
///
/// Setup must outlive bloop. If bloop runs inside a job that kills its processes when the job
/// closes (some launchers and terminals do this), setup is started outside that job; a job
/// that forbids breaking away gets setup as a normal child instead.
pub fn launch_installer(path: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        use bloop::linux_update::{InstallMode, relaunch_command, replace};
        let InstallMode::Replace { appimage } = linux_install_mode() else {
            return Err("This copy of bloop can't update itself.".into());
        };
        replace(path, &appimage).map_err(|e| format!("Couldn't replace bloop: {e}"))?;
        let mut command = relaunch_command(&appimage, std::process::id());
        linux::child_env(&mut command);
        command.spawn().map(drop).map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "linux"))]
    {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
            if bloop::update::installer_command(path)
                .creation_flags(CREATE_BREAKAWAY_FROM_JOB)
                .spawn()
                .is_ok()
            {
                return Ok(());
            }
        }
        bloop::update::installer_command(path)
            .spawn()
            .map(drop)
            .map_err(|e| e.to_string())
    }
}

/// What's playing in the app Windows treats as the current media session (Spotify, a browser
/// tab, â€¦), plus the speakers' volume.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct NowPlaying {
    /// Nothing when no app has a media session.
    pub track: Option<Track>,
    /// Master volume 0.0â€“1.0 and mute, when there are speakers.
    pub volume: Option<(f32, bool)>,
}

#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub can_previous: bool,
    pub can_next: bool,
    pub can_toggle: bool,
    /// Where the track is, when the app reports a length (live streams don't).
    pub timeline: Option<Timeline>,
    /// The album art, when the app provides one.
    pub art: Option<Art>,
}

/// A track's position as the app last reported it. The UI moves it on from `reported`
/// while playing, so nothing here needs re-reading every second.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Timeline {
    /// Seconds from the start of the track at `reported`.
    pub position: f32,
    /// The track's length in seconds (more than 0).
    pub duration: f32,
    /// When the app reported `position`, in milliseconds since the Unix epoch.
    pub reported: i64,
    /// Playback speed, 1.0 normally.
    pub rate: f32,
    /// Whether the app accepts a new position.
    pub can_seek: bool,
}

/// Album art, scaled down and decoded to RGBA on the media thread.
#[derive(Clone)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Art {
    /// A hash of the pixels: the same picture keeps the same id.
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: std::sync::Arc<[u8]>,
}

impl PartialEq for Art {
    fn eq(&self, other: &Self) -> bool {
        (self.id, self.width, self.height) == (other.id, other.width, other.height)
    }
}

impl std::fmt::Debug for Art {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Art({:x}, {}x{})", self.id, self.width, self.height)
    }
}

/// The largest thumbnail bloop reads, in bytes; larger ones are skipped.
#[cfg(windows)]
const MAX_ART_BYTES: u64 = 4 * 1024 * 1024;
/// Thumbnails larger than this on either side are skipped rather than decoded.
#[cfg(windows)]
const MAX_ART_SOURCE: u32 = 4096;
/// The decoded art's longer side, in pixels (enough for the 60 px tile at 300 %).
#[cfg(windows)]
const ART_SIDE: u32 = 192;

/// Builds a [`Timeline`] from GSMTC's values (100 ns ticks; `updated` is a Windows
/// `DateTime`, ticks since 1601). `None` without a length, as for live streams.
#[cfg_attr(not(windows), allow(dead_code))]
fn timeline_from(
    start: i64,
    end: i64,
    position: i64,
    updated: i64,
    rate: f32,
    can_seek: bool,
) -> Option<Timeline> {
    /// 100 ns ticks between 1601-01-01 and 1970-01-01.
    const EPOCH_GAP: i64 = 116_444_736_000_000_000;
    let duration = (end - start) as f64 / 1e7;
    if duration.is_nan() || duration <= 0.5 {
        return None;
    }
    let position = ((position - start) as f64 / 1e7).clamp(0.0, duration);
    Some(Timeline {
        position: position as f32,
        duration: duration as f32,
        reported: if updated > EPOCH_GAP {
            (updated - EPOCH_GAP) / 10_000
        } else {
            0
        },
        rate: if rate.is_finite() && rate > 0.0 {
            rate
        } else {
            1.0
        },
        can_seek,
    })
}

/// Decides which of the media thread's readings go to the UI.
#[derive(Default)]
#[cfg_attr(not(windows), allow(dead_code))]
struct Reporter {
    /// The last reading, sent or not: the same one again is never news. Right after a seek
    /// the player often still reports where it was.
    seen: Option<NowPlaying>,
    /// The last reading sent.
    sent: Option<NowPlaying>,
    /// A seek was asked for and nothing has been sent since.
    seeked: bool,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Reporter {
    /// Whether to send this reading.
    fn take(&mut self, now: &NowPlaying) -> bool {
        if self.seen.as_ref() == Some(now) {
            return false;
        }
        self.seen = Some(now.clone());
        if !worth_reporting(self.sent.as_ref(), now, self.seeked) {
            return false;
        }
        self.seeked = false;
        self.sent = Some(now.clone());
        true
    }
}

/// Whether the UI needs `now`, given the last report it got. Players repeat their position
/// every few seconds; one the UI has already worked out for itself is left out, so a closed
/// notch isn't redrawn for it. `exact` takes any difference (after a seek, whose outcome the
/// UI has only guessed).
#[cfg_attr(not(windows), allow(dead_code))]
fn worth_reporting(last: Option<&NowPlaying>, now: &NowPlaying, exact: bool) -> bool {
    let Some(last) = last else {
        return true;
    };
    if last == now {
        return false;
    }
    if exact || last.volume != now.volume {
        return true;
    }
    let (Some(a), Some(b)) = (&last.track, &now.track) else {
        return true;
    };
    let (Some(from), Some(to)) = (a.timeline, b.timeline) else {
        return true;
    };
    let same_details = Track {
        timeline: None,
        ..a.clone()
    } == Track {
        timeline: None,
        ..b.clone()
    };
    !(same_details && expected(&from, &to, b.playing))
}

/// Whether `to` is where `from` would have got to by itself, within a second.
#[cfg_attr(not(windows), allow(dead_code))]
fn expected(from: &Timeline, to: &Timeline, playing: bool) -> bool {
    if from.reported <= 0
        || to.reported <= 0
        || from.can_seek != to.can_seek
        || from.rate != to.rate
        || (from.duration - to.duration).abs() > 0.5
    {
        return false;
    }
    let moved = if playing {
        (to.reported - from.reported) as f32 / 1000.0 * from.rate
    } else {
        0.0
    };
    let position = (from.position + moved).clamp(0.0, from.duration);
    (position - to.position).abs() < 1.0
}

/// A media control from the UI.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum MediaControl {
    /// Re-read everything (the panel opened).
    Refresh,
    TogglePlay,
    /// "Hey bloop" pauses what's playing, and `Play` resumes that same session afterwards
    /// (not whichever is current by then).
    Pause,
    Play,
    Next,
    Previous,
    SetVolume(f32),
    ToggleMute,
    /// Jump to this many seconds into the track.
    Seek(f32),
}

#[cfg(windows)]
enum MediaSignal {
    /// A session event fired; re-read.
    Changed,
    /// The track's details changed (title, art): re-read, including the art.
    Properties,
    Control(MediaControl),
}

/// Runs the media thread: subscribes to Windows' media sessions and reports changes as
/// `Event::Media`. Event-driven: it sleeps on a channel until Windows or the UI signals.
#[cfg(windows)]
fn spawn_media(
    events: tokio::sync::mpsc::UnboundedSender<Event>,
) -> Option<std::sync::mpsc::Sender<MediaSignal>> {
    let (tx, rx) = std::sync::mpsc::channel::<MediaSignal>();
    let signal = tx.clone();
    std::thread::Builder::new()
        .name("bloop-media".into())
        .spawn(move || {
            if let Err(error) = media_loop(&events, &signal, &rx) {
                tracing::warn!("media controls unavailable: {error}");
            }
        })
        .ok()?;
    Some(tx)
}

#[cfg(windows)]
fn media_loop(
    events: &tokio::sync::mpsc::UnboundedSender<Event>,
    signal: &std::sync::mpsc::Sender<MediaSignal>,
    inbox: &std::sync::mpsc::Receiver<MediaSignal>,
) -> windows::core::Result<()> {
    use windows::{
        Foundation::TypedEventHandler,
        Media::Control::{
            GlobalSystemMediaTransportControlsSession as Session,
            GlobalSystemMediaTransportControlsSessionManager as Manager,
            GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
        },
        Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx},
    };
    // SAFETY: initialises COM (multithreaded) for this thread, which lives for the app.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
    let manager = Manager::RequestAsync()?.join()?;
    /// An event handler that only wakes this thread to re-read.
    fn changed<S: windows::core::RuntimeType + 'static, A: windows::core::RuntimeType + 'static>(
        tx: std::sync::mpsc::Sender<MediaSignal>,
    ) -> TypedEventHandler<S, A> {
        TypedEventHandler::new(move |_, _| {
            let _ = tx.send(MediaSignal::Changed);
            Ok(())
        })
    }
    /// The handler for the track's details, which also re-reads the art.
    fn properties<
        S: windows::core::RuntimeType + 'static,
        A: windows::core::RuntimeType + 'static,
    >(
        tx: std::sync::mpsc::Sender<MediaSignal>,
    ) -> TypedEventHandler<S, A> {
        TypedEventHandler::new(move |_, _| {
            let _ = tx.send(MediaSignal::Properties);
            Ok(())
        })
    }
    manager.CurrentSessionChanged(&changed(signal.clone()))?;
    // The session whose events we hold, with its subscription tokens.
    let mut watched: Option<(Session, [i64; 3])> = None;
    // The current session's art, read when its details change (never on a timer).
    let mut art: Option<Art> = None;
    let mut reporter = Reporter::default();
    // The session `MediaControl::Pause` paused, which `Play` resumes.
    let mut paused: Option<Session> = None;
    let mut next = Some(MediaSignal::Changed);
    loop {
        let message = match next.take() {
            Some(message) => message,
            None => match inbox.recv() {
                Ok(message) => message,
                Err(_) => return Ok(()),
            },
        };
        let session = manager.GetCurrentSession().ok();
        let mut reread_art = matches!(message, MediaSignal::Properties);
        if let MediaSignal::Control(control) = message {
            let result = match (control, &session) {
                (MediaControl::TogglePlay, Some(s)) => {
                    s.TryTogglePlayPauseAsync()?.join().map(drop)
                }
                (MediaControl::Pause, Some(s)) => {
                    paused = Some(s.clone());
                    s.TryPauseAsync()?.join().map(drop)
                }
                (MediaControl::Play, _) => match paused.take() {
                    // A closed session's call fails, which is only logged.
                    Some(s) => s.TryPlayAsync().and_then(|op| op.join()).map(drop),
                    None => Ok(()),
                },
                (MediaControl::Next, Some(s)) => s.TrySkipNextAsync()?.join().map(drop),
                (MediaControl::Previous, Some(s)) => s.TrySkipPreviousAsync()?.join().map(drop),
                (MediaControl::SetVolume(level), _) => {
                    set_volume(Some(level), None);
                    Ok(())
                }
                (MediaControl::ToggleMute, _) => {
                    if let Some((_, muted)) = read_volume() {
                        set_volume(None, Some(!muted));
                    }
                    Ok(())
                }
                (MediaControl::Seek(seconds), Some(s)) => {
                    reporter.seeked = true;
                    seek(s, seconds)
                }
                _ => Ok(()),
            };
            if let Err(error) = result {
                tracing::debug!("media control failed: {error}");
            }
        }
        // Follow the current session's own events.
        let same = match (&watched, &session) {
            (Some((w, _)), Some(s)) => w == s,
            (None, None) => true,
            _ => false,
        };
        if !same {
            if let Some((old, [a, b, c])) = watched.take() {
                let _ = old.RemovePlaybackInfoChanged(a);
                let _ = old.RemoveMediaPropertiesChanged(b);
                let _ = old.RemoveTimelinePropertiesChanged(c);
            }
            if let Some(s) = &session {
                let a = s.PlaybackInfoChanged(&changed(signal.clone()))?;
                let b = s.MediaPropertiesChanged(&properties(signal.clone()))?;
                let c = s.TimelinePropertiesChanged(&changed(signal.clone()))?;
                watched = Some((s.clone(), [a, b, c]));
            }
            art = None;
            reread_art = true;
        }
        let track = session.as_ref().and_then(|s| {
            let info = s.GetPlaybackInfo().ok()?;
            let controls = info.Controls().ok()?;
            let props = s.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
            if reread_art {
                art = read_art(&props);
            }
            let playing = info.PlaybackStatus().ok() == Some(Status::Playing);
            let rate = info.PlaybackRate().and_then(|r| r.Value()).unwrap_or(1.0) as f32;
            let can_seek = controls.IsPlaybackPositionEnabled().unwrap_or(false);
            let timeline = s.GetTimelineProperties().ok().and_then(|t| {
                timeline_from(
                    t.StartTime().ok()?.Duration,
                    t.EndTime().ok()?.Duration,
                    t.Position().ok()?.Duration,
                    t.LastUpdatedTime().ok()?.UniversalTime,
                    rate,
                    can_seek,
                )
            });
            Some(Track {
                title: props.Title().map(|t| t.to_string()).unwrap_or_default(),
                artist: props.Artist().map(|t| t.to_string()).unwrap_or_default(),
                playing,
                can_previous: controls.IsPreviousEnabled().unwrap_or(false),
                can_next: controls.IsNextEnabled().unwrap_or(false),
                can_toggle: controls.IsPlayPauseToggleEnabled().unwrap_or(false),
                timeline,
                art: art.clone(),
            })
        });
        let now = NowPlaying {
            track: track.filter(|t| !t.title.is_empty()),
            volume: read_volume(),
        };
        if reporter.take(&now) && events.send(Event::Media(now)).is_err() {
            return Ok(());
        }
    }
}

/// Asks the session to jump to `seconds` into the track, when it allows seeking.
#[cfg(windows)]
fn seek(
    session: &windows::Media::Control::GlobalSystemMediaTransportControlsSession,
    seconds: f32,
) -> windows::core::Result<()> {
    let allowed = session
        .GetPlaybackInfo()
        .and_then(|i| i.Controls())
        .and_then(|c| c.IsPlaybackPositionEnabled())
        .unwrap_or(false);
    if !allowed || !seconds.is_finite() {
        return Ok(());
    }
    let start = session
        .GetTimelineProperties()
        .and_then(|t| t.StartTime())
        .map_or(0, |t| t.Duration);
    let ticks = start + (f64::from(seconds.max(0.0)) * 1e7) as i64;
    session
        .TryChangePlaybackPositionAsync(ticks)?
        .join()
        .map(drop)
}

/// Reads and decodes the track's thumbnail with Windows' own image decoders, scaled so its
/// longer side is at most [`ART_SIDE`]. `None` without art, or when it is too large.
#[cfg(windows)]
fn read_art(
    props: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties,
) -> Option<Art> {
    use std::hash::{Hash, Hasher};
    use windows::Graphics::Imaging::{
        BitmapAlphaMode, BitmapDecoder, BitmapInterpolationMode, BitmapPixelFormat,
        BitmapTransform, ColorManagementMode, ExifOrientationMode,
    };
    let stream = props.Thumbnail().ok()?.OpenReadAsync().ok()?.join().ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size > MAX_ART_BYTES {
        return None;
    }
    let decoder = BitmapDecoder::CreateAsync(&stream).ok()?.join().ok()?;
    let (width, height) = (decoder.PixelWidth().ok()?, decoder.PixelHeight().ok()?);
    if width == 0 || height == 0 || width > MAX_ART_SOURCE || height > MAX_ART_SOURCE {
        return None;
    }
    let (width, height) = art_size(width, height);
    let transform = BitmapTransform::new().ok()?;
    transform.SetScaledWidth(width).ok()?;
    transform.SetScaledHeight(height).ok()?;
    transform
        .SetInterpolationMode(BitmapInterpolationMode::Fant)
        .ok()?;
    let pixels = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Rgba8,
            BitmapAlphaMode::Straight,
            &transform,
            ExifOrientationMode::IgnoreExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )
        .ok()?
        .join()
        .ok()?
        .DetachPixelData()
        .ok()?;
    if pixels.len() != width as usize * height as usize * 4 {
        return None;
    }
    let mut hasher = std::hash::DefaultHasher::new();
    pixels.as_slice().hash(&mut hasher);
    Some(Art {
        id: hasher.finish(),
        width,
        height,
        rgba: std::sync::Arc::from(pixels.as_slice()),
    })
}

/// The decoded size for a `width` x `height` thumbnail: the longer side at most
/// [`ART_SIDE`], the aspect kept, never upscaled.
#[cfg(windows)]
fn art_size(width: u32, height: u32) -> (u32, u32) {
    let longer = width.max(height);
    if longer <= ART_SIDE {
        return (width, height);
    }
    let scale = |side: u32| ((u64::from(side) * u64::from(ART_SIDE)) / u64::from(longer)).max(1);
    (scale(width) as u32, scale(height) as u32)
}

#[cfg(windows)]
fn endpoint_volume() -> Option<windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume> {
    use windows::Win32::{
        Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender},
        System::Com::{CLSCTX_ALL, CoCreateInstance},
    };
    // SAFETY: standard COM activation; called on the media thread, which initialised COM.
    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok()?;
    // SAFETY: live enumerator; the device and its volume interface are owned here.
    unsafe {
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        device.Activate(CLSCTX_ALL, None).ok()
    }
}

#[cfg(windows)]
fn read_volume() -> Option<(f32, bool)> {
    let volume = endpoint_volume()?;
    // SAFETY: plain getters on a live COM interface.
    unsafe {
        Some((
            volume.GetMasterVolumeLevelScalar().ok()?,
            volume.GetMute().ok()?.as_bool(),
        ))
    }
}

#[cfg(windows)]
fn set_volume(level: Option<f32>, mute: Option<bool>) {
    let Some(volume) = endpoint_volume() else {
        return;
    };
    // SAFETY: setters on a live COM interface; a null event-context GUID is allowed.
    unsafe {
        if let Some(level) = level {
            let _ = volume.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null());
        }
        if let Some(mute) = mute {
            let _ = volume.SetMute(mute, std::ptr::null());
        }
    }
}

/// How loud the microphone is right now, shared between the recording thread (which
/// writes the RMS of each packet) and the UI (which reads it on its animation ticks).
#[derive(Debug, Clone, Default)]
pub struct MicLevel(std::sync::Arc<std::sync::atomic::AtomicU32>);

impl MicLevel {
    /// The latest packet's RMS, 0.0 (silence) up to about 1.0.
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(std::sync::atomic::Ordering::Relaxed))
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    fn set(&self, level: f32) {
        self.0
            .store(level.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }

    /// Records the RMS of `samples`.
    #[cfg_attr(not(windows), allow(dead_code))]
    fn measure(&self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        let power = samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
        self.set(power.sqrt());
    }
}

/// A microphone recording in progress (dictation). Audio arrives as 16 kHz mono f32,
/// converted by Windows' audio engine. Dropping it stops the recording.
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Recorder {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<Result<Vec<f32>, String>>>,
}

impl Recorder {
    /// Opens the default microphone and starts recording on a worker thread, reporting
    /// how loud it is to `level` as it goes.
    pub fn start(level: MicLevel) -> Result<Recorder, String> {
        #[cfg(windows)]
        {
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let (ready_tx, ready_rx) = std::sync::mpsc::channel();
            let flag = stop.clone();
            let thread = std::thread::Builder::new()
                .name("bloop-mic".into())
                .spawn(move || {
                    let max =
                        bloop::dictation::MAX_SECONDS * bloop::dictation::SAMPLE_RATE as usize;
                    let mut audio = Vec::with_capacity(16_000 * 10);
                    let result = capture(&flag, &ready_tx, &mut |samples| {
                        level.measure(samples);
                        audio.extend_from_slice(samples);
                        audio.len() < max
                    });
                    level.set(0.0);
                    result?;
                    audio.truncate(max);
                    Ok(audio)
                })
                .map_err(|e| e.to_string())?;
            match ready_rx.recv_timeout(std::time::Duration::from_secs(5)) {
                Ok(Ok(())) => Ok(Recorder {
                    stop,
                    thread: Some(thread),
                }),
                Ok(Err(error)) => {
                    let _ = thread.join();
                    Err(error)
                }
                Err(_) => {
                    stop.store(true, std::sync::atomic::Ordering::Release);
                    Err("The microphone didn't start.".into())
                }
            }
        }
        #[cfg(not(windows))]
        {
            let _ = level;
            Err("Dictation isn't supported on this platform yet.".into())
        }
    }

    /// Stops and returns the audio (16 kHz mono).
    pub fn finish(mut self) -> Result<Vec<f32>, String> {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        self.thread
            .take()
            .ok_or("Not recording.")?
            .join()
            .map_err(|_| "The microphone thread failed.".to_owned())?
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
    }
}

impl std::fmt::Debug for Recorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Recorder")
    }
}

#[cfg(windows)]
/// Streams the default microphone as 16 kHz mono to `sink` until `stop` is set or `sink`
/// returns false. `ready` hears once whether the microphone opened.
fn capture(
    stop: &std::sync::atomic::AtomicBool,
    ready: &std::sync::mpsc::Sender<Result<(), String>>,
    sink: &mut dyn FnMut(&[f32]) -> bool,
) -> Result<(), String> {
    use windows::Win32::{
        Foundation::CloseHandle,
        Media::Audio::{
            AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
            AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient,
            IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eCapture, eConsole,
        },
        System::{
            Com::{
                CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
            },
            Threading::{CreateEventW, WaitForSingleObject},
        },
    };
    let rate = bloop::dictation::SAMPLE_RATE;
    // SAFETY: initialises COM for this worker thread only; balanced by CoUninitialize below.
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let result = (|| -> Result<(), String> {
        let fail = |what: &str, e: windows::core::Error| format!("{what}: {}", e.message());
        // SAFETY: standard COM activation of the system device enumerator.
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .map_err(|e| fail("No audio devices", e))?;
        // SAFETY: enumerator is a live COM object; the returned device is owned by us.
        let device = unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, eConsole) }
            .map_err(|e| fail("No microphone found", e))?;
        // SAFETY: activates an IAudioClient on the live device with default parameters.
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None) }
            .map_err(|e| fail("Couldn't open the microphone", e))?;
        let format = WAVEFORMATEX {
            wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
            nChannels: 1,
            nSamplesPerSec: rate,
            nAvgBytesPerSec: rate * 4,
            nBlockAlign: 4,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        // SAFETY: `format` outlives the call; a 200 ms shared-mode buffer with event callback,
        // the engine converting to our 16 kHz mono float format.
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                2_000_000,
                0,
                &format,
                None,
            )
        }
        .map_err(|e| fail("Couldn't start the microphone", e))?;
        // SAFETY: an unnamed auto-reset event owned by this function and closed below.
        let event = unsafe { CreateEventW(None, false, false, None) }.map_err(|e| e.to_string())?;
        let run = (|| -> Result<(), String> {
            // SAFETY: the event handle is valid until CloseHandle below.
            unsafe { client.SetEventHandle(event) }.map_err(|e| e.to_string())?;
            // SAFETY: the client was initialised for capture above.
            let capture: IAudioCaptureClient =
                unsafe { client.GetService() }.map_err(|e| e.to_string())?;
            // SAFETY: initialised client; stopped below before it is released.
            unsafe { client.Start() }.map_err(|e| fail("Couldn't start the microphone", e))?;
            let _ = ready.send(Ok(()));
            let silence = vec![0.0f32; rate as usize];
            let mut more = true;
            while more && !stop.load(std::sync::atomic::Ordering::Acquire) {
                // SAFETY: valid event handle; waits at most 100 ms so `stop` is seen promptly.
                let _ = unsafe { WaitForSingleObject(event, 100) };
                loop {
                    // SAFETY: the capture client is live while the stream runs.
                    let packet =
                        unsafe { capture.GetNextPacketSize() }.map_err(|e| e.to_string())?;
                    if packet == 0 {
                        break;
                    }
                    let mut data = std::ptr::null_mut();
                    let mut frames = 0u32;
                    let mut flags = 0u32;
                    // SAFETY: out-pointers are valid locals; the buffer is released below.
                    unsafe { capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None) }
                        .map_err(|e| e.to_string())?;
                    let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                    if silent || data.is_null() {
                        more &= sink(&silence[..(frames as usize).min(silence.len())]);
                    } else {
                        // SAFETY: the engine hands out `frames` mono f32 frames at `data`
                        // until ReleaseBuffer; they are copied out before releasing.
                        let samples = unsafe {
                            std::slice::from_raw_parts(data.cast::<f32>(), frames as usize)
                        };
                        more &= sink(samples);
                    }
                    // SAFETY: releases exactly the frames GetBuffer handed out.
                    unsafe { capture.ReleaseBuffer(frames) }.map_err(|e| e.to_string())?;
                }
            }
            // SAFETY: stops the stream started above.
            let _ = unsafe { client.Stop() };
            Ok(())
        })();
        // SAFETY: closes the event created above; nothing waits on it any more.
        let _ = unsafe { CloseHandle(event) };
        run
    })();
    if com.is_ok() {
        // SAFETY: balances the successful CoInitializeEx above on the same thread.
        unsafe { CoUninitialize() };
    }
    if let Err(error) = &result {
        let _ = ready.send(Err(error.clone()));
    }
    result
}

/// "Hey bloop": an always-on microphone stream cut into speech segments by a cheap voice
/// detector. Segments go to `segments`; transcribing them is the caller's job. While
/// paused, the microphone is closed (the Windows mic indicator goes out).
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Listener {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    paused: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Listener {
    /// Starts listening. Errors (no microphone) are sent as `Err` and retried every 10 s.
    pub fn start(
        segments: std::sync::mpsc::Sender<Result<bloop::dictation::Segment, String>>,
    ) -> Listener {
        #[cfg(windows)]
        use std::sync::atomic::Ordering;
        use std::sync::{Arc, atomic::AtomicBool};
        let stop = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));
        let (stop_flag, pause_flag) = (stop.clone(), paused.clone());
        let thread = std::thread::Builder::new()
            .name("bloop-wake-mic".into())
            .spawn(move || {
                #[cfg(windows)]
                while !stop_flag.load(Ordering::Acquire) {
                    if pause_flag.load(Ordering::Acquire) {
                        // Woken by `set_paused(false)` or drop.
                        std::thread::park();
                        continue;
                    }
                    let mut vad =
                        bloop::dictation::Vad::new(700, bloop::dictation::WAKE_CHUNK_SECS);
                    let (ready_tx, _ready_rx) = std::sync::mpsc::channel();
                    let result = capture(&stop_flag, &ready_tx, &mut |samples| {
                        for segment in vad.push_segments(samples) {
                            if segments.send(Ok(segment)).is_err() {
                                stop_flag.store(true, Ordering::Release);
                            }
                        }
                        !pause_flag.load(Ordering::Acquire)
                    });
                    if let Err(error) = result {
                        if segments.send(Err(error)).is_err() {
                            return;
                        }
                        std::thread::park_timeout(std::time::Duration::from_secs(10));
                    }
                }
                #[cfg(not(windows))]
                {
                    let _ = (stop_flag, pause_flag);
                    let _ = segments.send(Err(
                        "\"Hey bloop\" isn't supported on this platform yet.".into(),
                    ));
                }
            })
            .ok();
        Listener {
            stop,
            paused,
            thread,
        }
    }

    /// Closes the microphone while `paused` (fullscreen, dictating, music playing).
    pub fn set_paused(&self, paused: bool) {
        let was = self
            .paused
            .swap(paused, std::sync::atomic::Ordering::AcqRel);
        if was
            && !paused
            && let Some(thread) = &self.thread
        {
            thread.thread().unpark();
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
    }
}

impl std::fmt::Debug for Listener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Listener")
    }
}

/// The native handle of an Iced window (Windows).
#[cfg(windows)]
fn hwnd_of(window: &dyn iced::window::Window) -> Option<windows::Win32::Foundation::HWND> {
    use iced::window::raw_window_handle::RawWindowHandle;
    let RawWindowHandle::Win32(handle) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    Some(windows::Win32::Foundation::HWND(handle.hwnd.get() as *mut _))
}

/// Makes the dictation bubble a tool window that never takes focus: dictated text is typed
/// into the window in front, so the bubble must never become it.
pub fn prepare_bubble(window: &dyn iced::window::Window) {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_APPWINDOW, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        };
        let Some(hwnd) = hwnd_of(window) else {
            return;
        };
        // SAFETY: hwnd is the live bubble window owned by this process.
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) };
        let style = (style & !(WS_EX_APPWINDOW.0 as isize))
            | (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0) as isize;
        // SAFETY: as above; only extended style bits change.
        unsafe { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style) };
    }
    #[cfg(not(windows))]
    let _ = window;
}

/// Shows the dictation bubble just under the text cursor of `target` (the window being
/// dictated into), or by the mouse pointer when that app doesn't report a caret
/// (Chromium, Electron and UWP apps often don't). Never activates the bubble.
pub fn show_bubble(window: &dyn iced::window::Window, target: isize) {
    #[cfg(windows)]
    {
        use windows::Win32::{
            Foundation::{HWND, POINT, RECT},
            Graphics::Gdi::{
                ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO,
                MonitorFromPoint,
            },
            UI::{
                HiDpi::GetDpiForWindow,
                WindowsAndMessaging::{
                    GUITHREADINFO, GetCursorPos, GetGUIThreadInfo, GetWindowRect,
                    GetWindowThreadProcessId, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOSIZE,
                    SWP_SHOWWINDOW, SetWindowPos,
                },
            },
        };
        let Some(hwnd) = hwnd_of(window) else {
            return;
        };
        // SAFETY: hwnd is the live bubble window.
        let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0;
        let gap = (6.0 * scale) as i32;
        let caret = (|| {
            let target = HWND(target as *mut _);
            // SAFETY: a stale or zero handle only makes the call return 0.
            let thread = unsafe { GetWindowThreadProcessId(target, None) };
            if thread == 0 {
                return None;
            }
            let mut info = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: `info` is a valid GUITHREADINFO with cbSize set.
            unsafe { GetGUIThreadInfo(thread, &mut info) }.ok()?;
            let rect = info.rcCaret;
            if info.hwndCaret.is_invalid() || rect.bottom <= rect.top {
                return None;
            }
            let mut point = POINT {
                x: rect.left,
                y: rect.bottom,
            };
            // SAFETY: hwndCaret came from the system; `point` is a valid local.
            unsafe { ClientToScreen(info.hwndCaret, &mut point) }
                .as_bool()
                .then_some(POINT {
                    x: point.x - gap,
                    y: point.y + gap,
                })
        })();
        let point = caret.or_else(|| {
            let mut cursor = POINT::default();
            // SAFETY: writes the pointer position into a valid local.
            unsafe { GetCursorPos(&mut cursor) }.ok()?;
            // Down and to the right, like a badge on the pointer.
            Some(POINT {
                x: cursor.x + 3 * gap,
                y: cursor.y + 4 * gap,
            })
        });
        let Some(mut point) = point else {
            return;
        };
        let mut own = RECT::default();
        // SAFETY: writes the bubble's rect into a valid local.
        let _ = unsafe { GetWindowRect(hwnd, &mut own) };
        let (w, h) = (own.right - own.left, own.bottom - own.top);
        // Keep it on the caret's screen, above the taskbar.
        // SAFETY: plain value arguments.
        let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` is a valid MONITORINFO with cbSize set.
        if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            let work = info.rcWork;
            if point.y + h > work.bottom {
                // No room below: sit above the caret line instead.
                point.y -= h + 3 * gap;
            }
            point.x = point.x.clamp(work.left, (work.right - w).max(work.left));
            point.y = point.y.clamp(work.top, (work.bottom - h).max(work.top));
        }
        // SAFETY: hwnd is live; NOACTIVATE keeps the foreground window where it is.
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                point.x,
                point.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        };
    }
    #[cfg(not(windows))]
    let _ = (window, target);
}

/// Hides the dictation bubble (it is kept for next time).
pub fn hide_bubble(window: &dyn iced::window::Window) {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
        if let Some(hwnd) = hwnd_of(window) {
            // SAFETY: hwnd is the live bubble window.
            let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
        }
    }
    #[cfg(not(windows))]
    let _ = window;
}

/// Where a window sits on screen: its top-left corner in physical pixels and its scale.
#[derive(Debug, Clone, Copy)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Origin {
    pub x: i32,
    pub y: i32,
    pub scale: f32,
}

/// The on-screen origin of `window` (the notch), for placing the voice overlay under it.
pub fn window_origin(window: &dyn iced::window::Window) -> Option<Origin> {
    #[cfg(windows)]
    {
        use windows::Win32::{
            Foundation::RECT, UI::HiDpi::GetDpiForWindow, UI::WindowsAndMessaging::GetWindowRect,
        };
        let hwnd = hwnd_of(window)?;
        let mut rect = RECT::default();
        // SAFETY: hwnd is a live window of this process; `rect` is a valid local.
        unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
        // SAFETY: as above.
        let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0;
        Some(Origin {
            x: rect.left,
            y: rect.top,
            scale,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

/// Shows the voice overlay at `size` (logical), centred on `centre` and `top` logical units
/// below `notch`'s origin, on top and without taking focus.
pub fn show_under(
    window: &dyn iced::window::Window,
    notch: Origin,
    centre: f32,
    top: f32,
    size: iced::Size,
) {
    #[cfg(windows)]
    {
        use windows::Win32::{
            Foundation::POINT,
            Graphics::Gdi::{
                GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
            },
            UI::WindowsAndMessaging::{HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos},
        };
        let Some(hwnd) = hwnd_of(window) else {
            return;
        };
        let s = notch.scale;
        let (w, h) = (
            (size.width * s).round() as i32,
            (size.height * s).round() as i32,
        );
        let mut x = notch.x + ((centre - size.width / 2.0) * s).round() as i32;
        let mut y = notch.y + (top * s).round() as i32;
        // Keep it on the notch's screen (a notch at the left or right edge would push it off).
        let anchor = POINT {
            x: notch.x + (centre * s).round() as i32,
            y: notch.y,
        };
        // SAFETY: plain value arguments.
        let monitor = unsafe { MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` is a valid MONITORINFO with cbSize set.
        if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            let work = info.rcWork;
            x = x.clamp(work.left, (work.right - w).max(work.left));
            y = y.clamp(work.top, (work.bottom - h).max(work.top));
        }
        // SAFETY: hwnd is live; NOACTIVATE keeps the foreground window where it is.
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        };
    }
    #[cfg(not(windows))]
    let _ = (window, notch, centre, top, size);
}

/// The window in front, to type dictated text back into it later.
pub fn foreground_window() -> isize {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
        // SAFETY: takes no arguments; returns a handle value we only compare.
        unsafe { GetForegroundWindow() }.0 as isize
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// Types `text` into the window in front as Unicode key events (the clipboard is never
/// touched). Refuses if a different window is now in front, and first waits for Ctrl,
/// Alt, Shift and Windows to be let go so the text can't trigger shortcuts.
pub fn type_text(text: &str, window: isize) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
            KEYEVENTF_UNICODE, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN,
            VK_SHIFT,
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let held = [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
                .iter()
                // SAFETY: reads global key state; no pointers.
                .any(|vk| unsafe { GetAsyncKeyState(i32::from(vk.0)) } < 0);
            if !held {
                break;
            }
            if std::time::Instant::now() >= deadline {
                return Err("Let go of Ctrl, Alt, Shift and Windows to type the text.".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if foreground_window() != window {
            return Err("You switched windows, so bloop didn't type it.".into());
        }
        let key = |unit: u16, up: bool| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: unit,
                    dwFlags: if up {
                        KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
                    } else {
                        KEYEVENTF_UNICODE
                    },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let inputs: Vec<INPUT> = text
            .replace(['\r', '\n'], " ")
            .encode_utf16()
            .flat_map(|unit| [key(unit, false), key(unit, true)])
            .collect();
        // SAFETY: `inputs` is a valid slice of keyboard INPUTs; the size is the struct size.
        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        if sent as usize != inputs.len() {
            return Err("Windows blocked typing into that window.".into());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (text, window);
        Err("Typing dictated text isn't supported on this platform yet.".into())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn timeline_reads_gsmtc_ticks() {
        // 100 ns ticks: a 3 minute track 30 s in, reported at the Unix epoch + 1 s.
        let epoch = 116_444_736_000_000_000_i64;
        let t = super::timeline_from(0, 1_800_000_000, 300_000_000, epoch + 10_000_000, 1.0, true)
            .unwrap();
        assert_eq!((t.position, t.duration, t.reported), (30.0, 180.0, 1000));
        assert!(t.can_seek);
        // A start offset is taken off, and a position past the end is held at the end.
        let t = super::timeline_from(50, 100_000_050, 200_000_050, 0, 1.0, false).unwrap();
        assert_eq!((t.position, t.duration, t.reported), (10.0, 10.0, 0));
        // Live streams report no length; a bogus rate counts as 1.
        assert!(super::timeline_from(0, 0, 5, 0, 1.0, true).is_none());
        let t = super::timeline_from(0, 100_000_000, 0, 0, f32::NAN, true).unwrap();
        assert_eq!(t.rate, 1.0);
    }

    #[test]
    fn positions_the_ui_already_knows_are_not_reported() {
        use super::{NowPlaying, Timeline, Track, worth_reporting};
        let at = |position: f32, reported: i64| NowPlaying {
            track: Some(Track {
                title: "Song".into(),
                playing: true,
                timeline: Some(Timeline {
                    position,
                    duration: 180.0,
                    reported,
                    rate: 1.0,
                    can_seek: true,
                }),
                ..Track::default()
            }),
            volume: Some((0.5, false)),
        };
        let last = at(30.0, 100_000);
        let worth = |now: &NowPlaying| worth_reporting(Some(&last), now, false);
        assert!(worth_reporting(None, &last, false), "the first report");
        assert!(!worth(&last), "nothing new");
        assert!(!worth(&at(35.2, 105_000)), "five seconds on, as expected");
        assert!(worth(&at(90.0, 105_000)), "someone sought in the player");
        assert!(worth(&at(30.0, 105_000)), "stalled");
        assert!(worth(&at(35.0, 0)), "no report time to go by");
        assert!(
            worth_reporting(Some(&last), &at(35.2, 105_000), true),
            "after a seek even an expected position corrects the UI's guess"
        );
        let mut paused = at(35.0, 105_000);
        paused.track.as_mut().unwrap().playing = false;
        assert!(worth(&paused), "paused");
        let mut next = at(35.0, 105_000);
        next.track.as_mut().unwrap().title = "Another".into();
        assert!(worth(&next), "another track");
        let mut louder = at(35.0, 105_000);
        louder.volume = Some((0.6, false));
        assert!(worth(&louder), "volume");

        // A seek in bloop: the player's old position, read again before it has moved,
        // must not pull the bar back; where it lands is sent.
        let mut reporter = super::Reporter::default();
        assert!(reporter.take(&at(30.0, 100_000)));
        assert!(!reporter.take(&at(35.0, 105_000)));
        reporter.seeked = true;
        assert!(!reporter.take(&at(35.0, 105_000)), "the position before");
        assert!(reporter.take(&at(90.0, 106_000)), "the position after");
    }

    #[cfg(windows)]
    #[test]
    fn art_is_scaled_down_never_up() {
        assert_eq!(super::art_size(100, 80), (100, 80));
        assert_eq!(super::art_size(1280, 720), (192, 108));
        assert_eq!(super::art_size(300, 3000), (19, 192));
        assert_eq!(super::art_size(4096, 1), (192, 1));
    }

    /// Starts the real media thread and waits for its first report.
    #[cfg(windows)]
    #[test]
    #[ignore = "reads this PC's media session and volume"]
    fn media_thread_reports_volume_and_session() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let control = super::spawn_media(tx).expect("media thread");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let first = loop {
            match rx.try_recv() {
                Ok(super::Event::Media(now)) => break now,
                Ok(_) => {}
                Err(_) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(_) => panic!("no media report"),
            }
        };
        println!(
            "track: {:?}",
            first
                .track
                .as_ref()
                .map(|t| (t.playing, t.can_next, t.timeline, &t.art))
        );
        println!("volume: {:?}", first.volume);
        assert!(first.volume.is_some(), "speakers should report a volume");
        // A refresh with nothing changed sends nothing new.
        control
            .send(super::MediaSignal::Control(super::MediaControl::Refresh))
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert!(rx.try_recv().is_err());
    }

    /// Listens for 20 s and reports this process's CPU time (the idle cost of "Hey bloop"
    /// without transcription). Nothing is recorded or kept beyond segment lengths.
    #[cfg(windows)]
    #[test]
    #[ignore = "opens the microphone for 20 s"]
    fn wake_listener_idle_cpu() {
        use windows::Win32::{
            Foundation::FILETIME,
            System::Threading::{GetCurrentProcess, GetProcessTimes},
        };
        fn cpu() -> f64 {
            let (mut a, mut b, mut k, mut u) = (
                FILETIME::default(),
                FILETIME::default(),
                FILETIME::default(),
                FILETIME::default(),
            );
            // SAFETY: valid out-pointers for the current process's times.
            unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u) }
                .unwrap();
            let t = |f: FILETIME| {
                ((u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime)) as f64 / 1e7
            };
            t(k) + t(u)
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let listener = super::Listener::start(tx);
        std::thread::sleep(std::time::Duration::from_secs(1));
        let (before, started) = (cpu(), std::time::Instant::now());
        std::thread::sleep(std::time::Duration::from_secs(20));
        let used = cpu() - before;
        let wall = started.elapsed().as_secs_f64();
        let results: Vec<_> = rx.try_iter().collect();
        assert!(
            results.iter().all(|r| r.is_ok()),
            "{:?}",
            results.iter().find(|r| r.is_err())
        );
        let segments: Vec<usize> = results
            .into_iter()
            .flatten()
            .map(|s| s.samples.len())
            .collect();
        drop(listener);
        println!(
            "cpu {:.3}s over {:.1}s = {:.2}% of one core; segments {:?}",
            used,
            wall,
            used / wall * 100.0,
            segments
        );
        assert!(
            used / wall < 0.05,
            "listening should stay under 5% of one core"
        );
    }

    /// Opens the default microphone for a second; only the sample count is checked.
    #[cfg(windows)]
    #[test]
    #[ignore = "opens the microphone"]
    fn microphone_records_16khz_mono() {
        let level = super::MicLevel::default();
        let recorder = super::Recorder::start(level.clone()).expect("microphone");
        std::thread::sleep(std::time::Duration::from_millis(1000));
        let audio = recorder.finish().expect("audio");
        println!("samples: {}, final level {}", audio.len(), level.get());
        assert_eq!(
            level.get(),
            0.0,
            "the level falls to silence once recording stops"
        );
        assert!((12_000..=20_000).contains(&audio.len()), "{}", audio.len());
        assert!(audio.iter().all(|s| s.is_finite()));
    }

    #[cfg(windows)]
    #[test]
    fn shortcuts_are_independent_and_keep_old_binding_on_failure() {
        use super::*;
        let mut shortcuts = Shortcuts::default();
        let mut registered = Vec::new();
        let mut change = |add, key| {
            if add {
                registered.push(key);
            } else {
                registered.retain(|k| *k != key);
            }
            Ok(())
        };
        shortcuts.apply(0, "Ctrl+Alt+B", &mut change).unwrap();
        shortcuts.apply(1, "Ctrl+Alt+C", &mut change).unwrap();
        let [Some(toggle), Some(ask), None, None] = shortcuts.0 else {
            panic!("both registered")
        };
        assert!(matches!(shortcuts.event(toggle.id()), Some(Event::Toggle)));
        assert!(matches!(shortcuts.event(ask.id()), Some(Event::Ask)));
        assert!(shortcuts.apply(1, "Ctrl+Alt+B", &mut change).is_err());
        assert!(shortcuts.apply(0, "Ctrl+Alt+C", &mut change).is_err());
        assert!(shortcuts.apply(1, "not a shortcut", &mut change).is_err());
        assert!(
            shortcuts
                .apply(1, "Ctrl+Alt+D", |_, _| Err("occupied".into()))
                .is_err()
        );
        assert_eq!(shortcuts.0, [Some(toggle), Some(ask), None, None]);
        // Dictation slots report press and release; they can't reuse another slot's keys.
        shortcuts.apply(2, "Ctrl+Alt+D", &mut change).unwrap();
        assert!(shortcuts.apply(3, "Ctrl+Alt+D", &mut change).is_err());
        let dictate = shortcuts.0[2].unwrap();
        assert!(matches!(
            shortcuts.dictation_event(dictate.id(), false),
            Some(Event::Dictate {
                prompt: false,
                pressed: false
            })
        ));
        assert!(shortcuts.event(dictate.id()).is_none());
        shortcuts.apply(2, "", &mut change).unwrap();
        shortcuts.apply(1, "", &mut change).unwrap();
        assert!(shortcuts.event(ask.id()).is_none());
        assert!(matches!(shortcuts.event(toggle.id()), Some(Event::Toggle)));
        shortcuts.apply(1, "", &mut change).unwrap();
        shortcuts.apply(0, "Ctrl+Alt+B", &mut change).unwrap();
        assert_eq!(registered, [toggle]);
    }

    #[test]
    fn placement_uses_physical_origin_and_target_scale() {
        use super::*;
        let area = [-2560, -120, 0, 1320];
        for (scale, width, height, inset) in [
            (1.0, 600, 400, 24),
            (1.5, 900, 600, 36),
            (2.0, 1200, 800, 48),
        ] {
            for (position, x) in [
                (NotchPosition::Centre, -2560 + (2560 - width) / 2),
                (NotchPosition::Left, -2560 + inset),
                (NotchPosition::Right, -inset - width),
            ] {
                assert_eq!(
                    physical_rect(area, scale, Size::new(600.0, 400.0), position),
                    PhysicalRect {
                        x,
                        y: -120,
                        width,
                        height
                    }
                );
            }
        }
        assert_eq!(
            physical_rect(
                [1920, 40, 4480, 1440],
                1.25,
                Size::new(601.0, 401.0),
                NotchPosition::Right
            ),
            PhysicalRect {
                x: 3699,
                y: 40,
                width: 751,
                height: 501
            }
        );
    }
    #[test]
    fn the_window_never_runs_past_the_work_area() {
        use super::*;
        let canvas = Size::new(600.0, 580.0);
        // (work area, scale, expected window height, expected logical work height)
        for (area, scale, height, work) in [
            // 1920 x 1080 at 100 %: room to spare.
            ([0, 0, 1920, 1032], 1.0, 580, 1032.0),
            // 1366 x 768 at 125 %, 50 px taskbar.
            ([0, 0, 1366, 718], 1.25, 718, 574.4),
            // 1920 x 1080 at 150 % and 175 %: the full panel fits.
            ([0, 0, 1920, 1032], 1.5, 870, 688.0),
            ([0, 0, 1920, 1032], 1.75, 1015, 589.714_3),
            // 1920 x 1080 at 200 %: cut to the work area.
            ([0, 0, 1920, 1032], 2.0, 1032, 516.0),
            // A secondary monitor above and left of the primary, taskbar on top.
            ([-2560, -1400, 0, -40], 2.0, 1160, 680.0),
            ([-1920, -1040, 0, -40], 2.0, 1000, 500.0),
        ] {
            let mut rect = physical_rect(area, scale, canvas, NotchPosition::Centre);
            assert_eq!(rect.y, area[1]);
            let got = fit_to_work_area(&mut rect, area, scale).unwrap();
            assert_eq!(rect.height, height, "{area:?} at {scale}");
            assert!((got - work).abs() < 0.01, "{got} != {work}");
            assert!(rect.y + rect.height <= area[3]);
        }
        // A window placed lower than the area's top only gets the room under it.
        let mut rect = physical_rect([0, 0, 1920, 1032], 2.0, canvas, NotchPosition::Centre);
        rect.y = 100;
        assert_eq!(
            fit_to_work_area(&mut rect, [0, 0, 1920, 1032], 2.0),
            Some(466.0)
        );
        assert_eq!(rect.height, 932);
        // Nonsense from the system leaves the rectangle alone.
        for (area, scale) in [
            ([0, 500, 1920, 500], 1.0),
            ([0, 0, 1920, 1032], 0.0),
            ([0, 0, 1920, 1032], f32::NAN),
        ] {
            let mut rect = physical_rect(area, 1.0, canvas, NotchPosition::Centre);
            let before = rect.height;
            assert_eq!(fit_to_work_area(&mut rect, area, scale), None);
            assert_eq!(rect.height, before);
        }
    }

    #[test]
    fn fullscreen_query_does_not_panic() {
        let _ = super::fullscreen_active();
    }

    #[test]
    fn system_reads_do_not_panic() {
        let _ = super::reduce_motion_system();
        let _ = super::light_theme_system();
    }

    #[cfg(windows)]
    #[test]
    fn second_instance_is_refused() {
        let name = r"Local\bloop-test-instance";
        let event = r"Local\bloop-test-open";
        let first = super::instance_named(name, event);
        assert!(first.is_some());
        assert!(super::instance_named(name, event).is_none());
        drop(first);
        assert!(super::instance_named(name, event).is_some());
    }

    #[cfg(windows)]
    #[test]
    fn run_value_round_trip() {
        let key = r"Software\bloop-test\Run";
        super::set_run_value(key, true).unwrap();
        let value = super::run_value(key).expect("value written");
        assert!(value.starts_with('"') && value.ends_with(" --background"));
        let exe = std::env::current_exe().unwrap();
        assert!(value.contains(exe.file_name().unwrap().to_str().unwrap()));
        super::set_run_value(key, false).unwrap();
        assert!(super::run_value(key).is_none());
        super::set_run_value(key, false).unwrap();
        super::delete_tree(r"Software\bloop-test");
    }

    #[cfg(windows)]
    #[test]
    fn migration_rewrites_old_value_and_never_creates_one() {
        use windows::{
            Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW},
            core::PCWSTR,
        };
        let key = r"Software\bloop-test-migrate\Run";
        super::migrate_run_value(key).unwrap();
        assert!(super::run_value(key).is_none());
        let exe = std::env::current_exe().unwrap();
        let old = super::wide(&format!("\"{}\"", exe.display()));
        let (k, n) = (super::wide(key), super::wide(super::RUN_VALUE));
        // SAFETY: strings are NUL-terminated; data pointer and byte length cover the same Vec.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(k.as_ptr()),
                PCWSTR(n.as_ptr()),
                REG_SZ.0,
                Some(old.as_ptr().cast()),
                (old.len() * 2) as u32,
            )
        }
        .ok()
        .unwrap();
        super::migrate_run_value(key).unwrap();
        let value = super::run_value(key).unwrap();
        assert!(value.ends_with(" --background"));
        super::delete_tree(r"Software\bloop-test-migrate");
    }

    #[test]
    fn needs_migration_only_for_a_stale_existing_value() {
        let exe = std::path::Path::new(r"C:\b.exe");
        let current = r#""C:\b.exe" --background"#;
        assert!(!super::needs_migration(None, exe));
        assert!(!super::needs_migration(Some(current), exe));
        assert!(super::needs_migration(Some(r#""C:\b.exe""#), exe));
        assert!(super::needs_migration(Some(r#""c:\B.exe""#), exe));
    }

    #[test]
    fn migration_leaves_another_copys_autostart_alone() {
        // A dev build must not take over the installed copy's sign-in entry, in either form.
        let dev = std::path::Path::new(r"C:\src\bloop\target\debug\bloop.exe");
        let installed = r#""C:\Users\u\AppData\Local\Programs\bloop\bloop.exe""#;
        assert!(!super::needs_migration(Some(installed), dev));
        let installed = r#""C:\Users\u\AppData\Local\Programs\bloop\bloop.exe" --background"#;
        assert!(!super::needs_migration(Some(installed), dev));
    }

    #[test]
    fn run_command_has_background_flag() {
        let cmd = super::run_command(std::path::Path::new(r"C:\Apps\bloop\bloop.exe"));
        assert_eq!(cmd, r#""C:\Apps\bloop\bloop.exe" --background"#);
    }
}
