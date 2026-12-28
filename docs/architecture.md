# Native island MVP

Decision (2026-11-06): Iced 0.14, DirectX 12 GPU rendering, one Cargo package.
Modules separate UI, provider transport, platform integration, and SQLite storage.
No browser runtime, inference process, or continuously running animation timer.
Split crates only when independent consumers justify public interfaces.

Iced exposes transparency, undecorated windows, logical DPI-aware sizes, window
levels, positioning, and subscriptions. The first software-rendered build used
34 MiB working set but lost unchanged content during transparent cursor redraws.
Softbuffer's GDI surface does not reliably support the required alpha composition.
The GPU build fixes that observed failure; selecting DirectX 12 alone reduces
unused backend loading. Slint offers declarative animation
and software rendering but adds a DSL and licensing choices. egui favors immediate
mode; native Win32 would require substantially more layout, text, and input code.

Sources verified before implementation:
- https://docs.rs/iced/0.14.0/iced/window/settings/struct.Settings.html
- https://docs.rs/iced/0.14.0/iced/window/enum.Position.html
- https://docs.rs/crate/iced/0.14.0/features
- https://slint.dev/get-started
- https://docs.typesafe.ai/llms.txt
- https://github.com/rust-windowing/softbuffer/issues/17
- https://docs.ollama.com/api/chat
- https://docs.ollama.com/api/streaming
- https://developers.openai.com/api/reference/resources/chat

Windows risks: transparent software surfaces, taskbar suppression, per-monitor DPI,
focus activation restrictions, hotkey collisions, and tray message-pump ownership.
Keep Win32 calls inside the platform module. A dedicated blocking Windows message
loop owns the tray and global shortcut; UI receives events without polling.

Provider boundary: Ollama NDJSON and OpenAI-compatible SSE (including llama.cpp and
Unsloth Studio). Bound frame/output/context sizes, distinguish failures from successful
completion, enforce connect/read/overall deadlines, and cancel by aborting the Iced task.
Remote endpoints are explicit configuration; plaintext HTTP restricted to loopback.
API keys come from BLOOP_API_KEY or Windows Credential Manager (`bloop/api-key`,
`secrets.rs`) and are never written to SQLite or logs.

ChatGPT plan usage uses a native OAuth client in `chatgpt.rs` with browser sign-in, a
temporary loopback callback, PKCE and signed ID token verification. The installation ID,
account registration and rotating session are stored together in a Windows DPAPI-protected
SQLite record. Model discovery and refresh happen during user actions. The ChatGPT provider
uses OpenAI's Responses API with `store: false`, streams into the existing chat transport,
and requires a completed event. The GUI receives account status and model names.
[OpenAI Docs](https://developers.openai.com/siwc/token-sharing-open-source)

CLI providers (2026-11-07): Claude Code and Codex run as one subprocess per message
(`cli.rs`) in chat-only mode. bloop never enables their tools: Claude gets `--tools ""`
and no MCP or settings; Codex runs read-only without the user's config, plugins, apps or
memories, and any tool event from either aborts the reply. They run in an empty
`<data dir>/cli` folder, read the prompt from stdin, and live in a Windows job object so
cancelling or quitting kills the whole process tree. Win32 calls for this stay in
`cli.rs` and `secrets.rs`.

Codex streaming (2026-11-11): `codex exec --json` only emits whole messages, so Codex now
runs as `codex app-server` (JSON-RPC over stdio), which streams `item/agentMessage/delta`.
The app server cannot skip the user's config, so bloop disables every tool feature on the
command line, reads the effective config over the protocol and disables each MCP server by
name in `thread/start`, uses a read-only ephemeral thread, picks Codex's default model via
`model/list` when none is set, drops `commentary`-phase messages, and still refuses any tool
item or server request. A CLI reply holds three pipe operations on tokio's blocking pool at
once, so the runtime allows `cli::BLOCKING_THREADS` (4) blocking threads.

Rich replies (2026-11-11): replies render with iced's `markdown` widget (`highlighter` feature:
syntect, pure Rust, about +2.9 MiB release size). `math.rs` rewrites inline TeX to Unicode
and display TeX (`$$…$$`, `\[…\]`) to ```` ```math ```` fences; `ui/rich.rs` lays those out
natively (fractions, scripts, roots, big operators, matrices) in Cambria Math, adds a Copy
button to code blocks, and opens only http(s)/mailto links. Each turn keeps a parsed
`Reply` that is extended incrementally while it streams.

Reply streaming and the TeX depth cap (2026-11-20): a reply only grows while it
streams, so `Reply::update` pushes new text into the existing `markdown::Content`
when it can prove the parse extends (`math::state` tracks the open fence; a clean
trailing line of the prose plus a clean delta means the merged line converts to
the old tail plus the delta). Anything else reparses, as before. The fast path
checks lengths only — the app passes the reply's text so far — so it is O(delta).
On the slow path the residual quadratic inside iced (`Content::push_str`
re-parses the leftover paragraph per update) is out of lane; the lane's
prepare/strip-per-update quadratics were removed. Separately, the TeX parser
recurses per nesting level (`Parser::rows` → `atom_with_scripts` → `argument` →
`group_body` → …). Thousands of nested `{` or `\frac{\frac{…` overflowed the UI
thread's stack (verified: `STATUS_STACK_OVERFLOW` on a 5000-deep repro before the
fix). `math.rs` now caps nesting at `MAX_DEPTH` (64); past it the parse sets
`cut`, loops stop, and `parse` falls back to `Node::Text(tex)` — the TeX is
shown as written. The layout recursion in `rich.rs` is bounded by the capped
tree, so it needs no separate guard.

Notch motion (2026-11-07): the OS window is created once at the open panel's size and is
never resized while animating; only the drawn notch changes size, driven by critically
damped springs (`motion.rs`) stepped on `window::frames()` (redraw-synced, no subscription
when settled). The window region is re-cut to the drawn outline whenever it moves a whole
pixel, so everything outside the notch stays click-through. Width, position, feel and reduce
motion come from `Config`; reduce motion follows Windows' "Animation effects" by default.
Header and sidebar icons come from a 4.5 KB subset of the Lucide icon font (ISC,
`assets/LUCIDE-LICENSE.txt`); word labels show if it fails to load.

Self-update (2026-11-07): `update.rs` asks the public GitHub Releases API for
`LaurentMaxhuni/bloop` 30 s after start and every 6 h (switchable in the app window), downloads
`bloop-setup-X.Y.Z.exe` into `<data dir>/updates` while hashing it, and keeps it only if its
SHA-256 matches the release's `.sha256` asset. Redirects may only go to GitHub's HTTPS hosts.
Installing saves state, starts the installer with `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART
/RELAUNCH=1` and quits; Inno waits for the `bloop-app` mutex and reopens bloop. The checksum
catches broken downloads, not a compromised GitHub account; the installer is not code-signed.
Releases are published with `installer/release.ps1` (GitHub CLI).

Jev considered for future intent/tool selection. Do not add a cloud dependency to
the local chat MVP. Future model proposals must pass a typed registry and code-owned
permissions; model confidence never grants permission. No shell/tool execution in
this milestone.

Performance targets are provisional.

Linux (2026-11-13, spec `docs/superpowers/specs/2026-11-13-linux-port-design.md`): bloop removes
`WAYLAND_DISPLAY` at the top of `main` so winit uses X11, which on Wayland desktops means
XWayland. Only X11 lets the notch keep itself on top and pick its position on every desktop;
native layer-shell would be sharper on KDE and wlroots but Iced can't create those surfaces and
GNOME has none. Child processes (links, CLIs, the relaunch after an update) get the original
`WAYLAND_DISPLAY` back. Everything lives in `src/platform/linux/`: `x11` (window type, SHAPE,
RandR placement, EWMH fullscreen), `tray` (StatusNotifierItem via ksni), `shortcuts`
(global-hotkey on X11, the GlobalShortcuts portal on Wayland), `portal` (theme and motion,
Save dialog, links), `desktop` (autostart and launcher entries, tiling rules), `instance`
(single instance over a Unix socket). Secrets use the Secret Service through oo7; the ChatGPT
session is a keyring item there, never in SQLite. Updates replace the AppImage in place.
Keyring status checks never unlock or create a keyring (only a read of a saved secret may
prompt), so the UI thread can't wait on a password dialog. On Linux both windows are
transparent because Iced chooses one surface alpha mode for all windows, and the notch sets its
own fixed size hints when it is placed because X11 window managers enforce winit's.
The first measured GPU baseline exceeds the provisional 50 MB target. A future
software compositor must preserve alpha correctly before replacing DirectX.

App window (2026-11-09): bloop is now an `iced::daemon` with two windows: the notch (always
present) and a decorated app window (900 × 620, min 720 × 520) created on demand and
dropped on close. It replaces the in-notch hub and hosts onboarding.
Window ids route cursor, focus and drawing to the right window; closing the app window never
quits, Quit lives in the tray. `launch.rs` decides what to open: first run shows only the
window (finishing or closing it brings up the notch; unfinished setup resumes next launch);
a manual launch opens notch and window; `--background` (the HKCU Run value and the update
relaunch) opens the notch only. A second launch signals the named event `Local\bloop-open`
and exits; the running copy opens or focuses the window. `bloop-app` stays the installer mutex.

Windows memory and idle timers (2026-11-20). Iced shares one wgpu device, queue and
text atlas across window renderers. Its close action removes the decorated window's
surface, renderer and widget cache. The notch keeps the compositor alive. Iced already
requests wgpu's memory-use allocation mode and a maximum frame latency of one. Keeping
system font fallback preserves multilingual replies and Windows glyphs. See
`docs/verification.md` for the renderer startup delta and retained memory after streaming.

Chat search waits 250 ms after the latest input and allows one SQLite scan at a time.
Scans borrow row JSON, stop at 100 matches in newest-first order, and leave the full chat
list available when the search field is cleared. The presence timer considers a peek
deadline only when the peek can expire. The collapsed notch skips the mascot clock when
there is no app window or pending reply reveal.

On Windows, closing the app window while the notch is settled and idle schedules
`HeapOptimizeResources` on the existing executor. Windows can decommit freed heap pages
after Iced drops the window. Completed, failed and cancelled replies discard spare
string capacity before saving or showing the final text. The parsed replies remain
available for the next open.

Windows renderer choice (2026-11-21). Windows compiles both Iced renderers
and keeps wgpu with DirectX 12 first. `BLOOP_RENDERER=software` selects
tiny-skia at startup when `ICED_BACKEND` is unset. The native notch region
still clips the transparent canvas and handles pointer hit testing for
either renderer. Tiny-skia reduces resident and private memory but spends
more process CPU during animations and streaming, so it stays an opt-in.
Linux retains its existing X11 and wgpu Vulkan/OpenGL ES paths. See
[Windows software renderer measurements](verification.md#windows-software-renderer-2026-11-21).

Release builds and signing (2026-11-11): releases are built by `.github/workflows/release.yml` on
GitHub's Windows runners from a pushed `v<version>` tag (`installer/release.ps1` creates it), not
on a personal PC, because SignPath Foundation (free certificates for open-source projects) signs
only automated builds of the public repository. The workflow signs `bloop.exe` before Inno Setup
packages it, then signs the installer; both steps are skipped until the SignPath secret and
variable exist, so unsigned releases keep working meanwhile. `build.rs` generates the version
resource from `Cargo.toml` for SignPath's product-name check. Alternatives: a purchased OV
certificate (needs a hardware token or cloud HSM, a yearly fee, and would keep local builds) and
Microsoft Artifact Signing (monthly fee; individual identities limited to a few countries).
Neither signs Inno's generated uninstaller without a local signing tool. Details:
`docs/code-signing.md`.

## Paced reveal and reply moods (2026-11-12)

Streaming worked end to end, but it didn't look like it. Measured against the real Codex CLI, a
short reply spent about 5 s thinking and then arrived in bursts over about 1.5 s, several
tokens per read, so the text seemed to appear all at once. The fix is in the UI, not the
providers: `Island::reveal` holds how many bytes of the newest reply are on screen. Each
mascot tick (33 ms) shows at least 3 more characters, or a sixth of the backlog when that is
larger. That is about 90 characters a second, and a large backlog drains within about a
second, so the reveal never lags far behind the model. The first characters show as soon as
they arrive. Stored history and model context always use the full text. With reduced motion
the reveal is off.

The reaction (happy, laughing or mad) waits until the reveal catches up. `Mood::for_reply`
picks it with a cheap word check: laughter ("haha", "lol", 😂) in the reply, or a joke
request in the prompt, means laughing, and a failed or stopped reply means mad. The chat
draws a small Bloop beside each reply. Only the newest one moves, and only on the ticks the
notch mascot already runs, so this adds no new timers. Older replies show Bloop asleep, as
does the newest after 45 s of quiet. The two new moods are Laughing (squeezed eyes, open
mouth, a bounce that fades) and Mad (slanted brows, frown, a brief tremble, an anger mark).

## Chats, model profiles and clipboard ask (2026-11-12)

- **Chats replace the single history.** A `chats` table holds one row per conversation
  (title, profile, destination, last change, turns as JSON). On first load the old
  `state.history` becomes one chat in a single transaction and is emptied, so the
  migration runs once. The old schema never recorded where that history was sent (the
  settings may have changed since), so the imported chat is marked `unknown` and bloop
  won't send it anywhere; it can be read, exported or deleted. A chat without turns is
  never written, so "New chat" costs nothing. Chat ids are creation times in
  milliseconds, assigned in the UI, so a save never needs a round trip to learn its id.
- **One storage queue.** Saves (settings plus the chat in the notch), renames, deletes and
  loads of whole chats run one at a time, in order, each with a snapshot taken when it was
  queued (`ui/jobs.rs`). A newer save replaces queued saves of the same chat; a delete
  drops that chat's queued saves and renames and runs after the one in flight. So
  switching chats can't lose the outgoing chat's last reply, an old save can't bring a
  deleted chat back, and opening a chat reads its newest turns. Quit and Restart to update
  wait for the queue to empty. Search reads outside the queue; it may miss a reply still
  being saved. (Found by Codex reviewing the first version, which tracked one save.)
- **A chat keeps its destination.** Each chat records where its first message went:
  `local` (a loopback endpoint) or `cloud:<provider or origin>`. bloop refuses to send a
  chat's history anywhere else, including Retry, which would resend an old prompt. Changing
  the default model or a profile's endpoint therefore can't move local context to a cloud
  service; the user starts a new chat instead. Switching profile in the notch does exactly
  that when the chat already has turns.
- **Profiles** are extra named provider/endpoint/model sets in the config (at most 8); the
  existing provider, endpoint and model stay the default profile, so older configs load
  unchanged. Sending swaps the chat's profile into a copy of the config, so the provider
  code didn't change.
- **Default profile (2026-11-12).** `default_profile` names the profile new chats start
  on (0, the built-in one, unless the user stars another). The built-in profile is shown
  as "Main" rather than "Default", because the default can now be any profile. The star
  applies and saves at once, like Appearance, and never touches unsaved Model page edits;
  Save keeps the stored value. Deleting the starred profile hands the star back to Main,
  and a saved file naming a missing profile loads with Main as the default. New chat now
  starts on the default instead of the current chat's profile, so the star means one
  thing everywhere. Deleting a profile asks first, as deleting a chat does.
- **Icons over long labels (2026-11-12).** Frequent actions (send, stop, copy, retry,
  edit, new chat, chat list, profile and chat row actions, page links on Home) are Lucide
  icons with a tooltip; they show their word until the icon font loads, as the header
  already did. Confirmations (Keep/Delete), Save, sign-in and setup keep text, where a
  wrong guess costs more. The font subset grew to 27 glyphs (10 KB); a test reads the
  font's cmap so a code point missing from the subset fails the build instead of drawing
  a box.
- **API keys follow the endpoint.** Saved keys are keyed by endpoint origin in Credential
  Manager (`bloop/api-key/<origin>`), so a profile for one server never sends the key
  saved for another. The old single key moves to the endpoint configured at first start.
  `BLOOP_API_KEY` still applies to every endpoint, as before. The single key an older
  bloop saved isn't moved automatically, because the endpoint may have changed since it
  was saved; the Model page offers to tie it to the endpoint shown, and it's never sent
  until the user does. A key typed into the field is dropped when the provider, profile or
  server changes, so it can't be saved for a server it wasn't pasted for.
- **Clipboard ask** is a second global hotkey (default Ctrl+Alt+Shift+A, empty turns it
  off). It reads clipboard text only when pressed, attaches up to 6 KiB below the
  question in a code fence longer than any backtick run inside it, and shows the text and
  the destination before anything is sent. The attachment belongs to the chat it was made
  in: New chat, opening another chat or a late clipboard read never carries it over. No image capture yet: many supported models
  can't read images, so a screen-region feature should go through local OCR first.
- **Markdown export** writes a chat through the standard Windows Save dialog; nothing is
  written without the user picking a file.

## Monitor placement (2026-11-12)

The notch uses physical HWND placement on its owning Iced event-loop thread. Shortcut
opening from the sliver targets the foreground application's monitor, ignoring our own
process, then the cursor, then primary. Other placements retain the current monitor.
The work-area origin stays physical; only canvas dimensions and edge inset are scaled.
Two synchronous SetWindowPos calls preserve activation and Z order: the first lets
winit 0.30.13 handle WM_DPICHANGED and its suggested rectangle, and the second restores
our exact requested rectangle after that handler returns. There is no timer or polling.
Initial window settings retain the existing primary_position logical-coordinate helper.
See Microsoft's SetWindowPos documentation:
https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-setwindowpos

## Connection diagnostics (2026-11-12)

The library's diagnose::test_connection returns a Report and has a ten-second overall
budget. HTTP providers reuse the existing bounded model-list GET (three seconds), without
sending chat content. ChatGPT first reads account/plan status and lists models only when
plan usage is enabled; at most one existing token-refresh request precedes that GET.
The refresh remains cancellation-safe and may finish persisting rotated credentials after
the diagnostic deadline. No new endpoint or background request is introduced.
CLI discovery uses cli::find on a blocking worker and does not start any program or claim
authentication was checked. Provider errors retain HTTP status and URL-stripped reqwest
causes so diagnostics can distinguish refused connections, TLS failures and timeouts.

## Markdown export helpers (2026-11-12)

export::markdown preserves turn text and marks interrupted replies before their content,
so an unfinished code fence cannot hide the marker. Suggested names remove Windows-invalid
characters and device names, trim dots/whitespace, and cap the complete name at 120 UTF-16
code units while preserving Unicode scalar boundaries. The library does no file I/O.
platform::save_file_dialog uses GetSaveFileNameW with call-local UTF-16 buffers, no owner
HWND or callbacks, a Markdown filter/default extension, overwrite confirmation and
OFN_NOCHANGEDIR. It runs on the caller's blocking worker and returns a path or cancellation;
the caller writes the file. The native call has its own modal message loop, so it does not
block Iced. No COM initialization or application window handle crosses threads.
API reference: https://learn.microsoft.com/windows/win32/api/commdlg/nf-commdlg-getsavefilenamew

## Self-update fixes (2026-11-12)

Why auto-update looked broken: the check, download and checksum all work against the real
v0.4.0 release, and so does the silent install. The problem was which copy runs.
`platform::migrate_autostart` rewrote the HKCU Run value whenever it differed from the
running exe, so starting a dev build (`target\debug\bloop.exe`) once made it the copy that
starts at sign-in. That copy holds the single-instance mutex, so the installed copy never runs
and never updates, and the dev build's version only changes when someone rebuilds it.
Migration now rewrites only this exe's own pre-`--background` value (`"<exe>"`, compared
without case) and leaves a value that names another exe alone. The in-app "Start with
Windows" switch still writes the running exe, because that is an explicit choice.

A failed scheduled check or download used to wait the full six hours. At sign-in the network
is often not up 30 s after start, so one failure could skip a whole day of checks. Retries now
come 5 min after a failure and double each time (10, 20, … min) up to the usual six hours,
and the delay resets after a success. No request is added while things work, and switching
auto-update off still stops every scheduled check. The only network access is still the
GitHub Releases check, the asset download and their GitHub redirects.

The installer is started through `update::installer_command`, shared by the app and the dry
run, so the arguments can't drift. It adds `/LOG=<updates>\install.log`, which makes a
failed update diagnosable after the fact. Setup is started with `CREATE_BREAKAWAY_FROM_JOB`
first, so it survives bloop's exit when a launcher put bloop in a kill-on-close job, and as a
plain child if the job forbids breaking away. `installer/bloop.iss` now waits up to 30 s
(was 15 s) for the mutex. If setup stops after bloop has quit but before installing anything,
its new `DeinitializeSetup` reopens the existing copy with `--background`, so a failed update
no longer leaves the user with no bloop at all.

`/DFixture` builds the same script as a separate app (its own AppId, name, mutex, folder,
shortcuts and Run value). `examples/update_dry_run.rs` uses it to run a real
install → check → download → verify → setup → relaunch cycle without touching an installed
bloop. A normal build compiles the script exactly as before.

## Custom instructions (2026-11-12)

Custom instructions are one global setting, edited on the Model page and saved with
the existing settings flow. Outer whitespace is trimmed; the text is capped at 2048
UTF-8 bytes to keep this per-message overhead small. Old configs default to empty.
The context builder appends a labelled `<instructions>` block after the unchanged
fixed system message, explicitly describing it as preferences, not permission to use
tools. Keeping it in the system message gives every provider the same context:
ChatGPT maps it to developer context, and CLIs retain their existing flattening of
the system message into a user-labelled turn. The entire system message, including
the block and its delimiters, counts against the 32 KiB context budget; old whole
pairs are dropped first, and the current prompt is always retained.
Save jobs box their config snapshot to keep the queue's enum small as settings grow.

## Context selector and dropdowns (2026-11-12)

`Config.context` stores a global `ContextMode`: Full (the default for old configs),
Last3, or OnlyMessage. Changing the notch selector applies and persists immediately,
including the settings draft, without saving pending Model page edits. Each send or
retry snapshots its turn limit (12, 3, or 0) into `model::context`; existing requests
are unaffected. The builder still keeps only complete whole pairs, newest first within
the 32 KiB budget, then emits them in chronological order. The system message, custom
instructions and current prompt remain in every mode. History stays stored and visible.

Notch dropdowns use 13 px text and [4, 10] padding; settings/setup use 15 px and [10, 14].
Iced widget 0.14.2 forwards pick-list padding to its overlay menu, so these changes also
enlarge menu items; `style::menu` controls colours/borders and has no item-padding field.
The smallest open panel is 480 px with 424 px inside its horizontal padding. The model
control is bounded to 156 px; the context selector keeps its full labels. The footer wraps
when controls need more room, including word fallbacks while the icon font is unavailable.

Code-block copy uses the existing Copy/Check glyphs and a tooltip, falling back to words.
Paste key reads the clipboard only on click and fills the draft without saving a secret;
late results for a different provider, endpoint or edited profile are ignored. Additional
retry, cancel, update-restart and setup-restart actions reuse existing glyphs and word
fallbacks. No dependency, font change, background read or network connection was added.

## Mascot outfits (2026-11-12)

Bloop's hat, eyewear, outfit and body colour are a `Look` saved with the settings
(`config.rs`, so the library still has no GUI code; unknown or missing parts load as the
default). `mascot.rs` draws them on the same 24-unit grid as the body. A hat would poke out
of the canvas, so each hat adds headroom (4–8 units) above the grid and Bloop is drawn a
little smaller in the same square; the antenna is hidden under any hat. A tinted coat uses a
fixed dark face so it reads in both themes, and accessory colours are fixed for the same
reason. The outfit is drawn under the face so a laughing mouth stays visible, the cape before
the body so it hangs behind. To make Bloop more present, the open notch's header shows it at
36 px (was 30), an empty chat greets you with a 72 px Bloop, and clicking it makes it laugh.
Appearance changes apply and save at once, like the rest of that page.

## Storage and runtime failure recovery (2026-11-20)

The storage queue retains a failed chat snapshot by ID. Opening or exporting that chat uses
the retained snapshot, and the next save retries it with the current settings. A later save
for the same chat supersedes the failed snapshot. Quit or update waits for those writes.
Save coalescing stops at a load, export, rename, or delete for the same chat so each operation
sees the right version. A pending delete leaves the chat and earlier saves intact until SQLite
confirms it. A failed delete leaves the transcript available.

Startup reads valid settings even if a conversation's turns are damaged. It leaves damaged
rows in the database and opens the most recent readable chat. Legacy migration claims the
exact original history and inserts it with a SQLite-assigned ID in the same transaction.
Settings and setup check the serialized settings limit before replacing the live config.

CLI streaming requires successful Windows job assignment before starting pipe workers.
Cancellation aborts both pipe workers and drops the process-tree guard. The total deadline
covers stream delivery when the consumer is blocked. At startup, cached update verification
runs on a blocking worker and checks asset and checksum file types and size limits before
hashing.


## The panel fits the work area (2026-11-20)

The window used to be a fixed 600 x 580 logical canvas. On a short or highly scaled
screen (1366 x 768 at 125 %, 1920 x 1080 at 200 %) that runs under the taskbar and hides
the prompt. `platform::place_on` now cuts the window's height to the work area below
its top and returns that area's logical height; the UI keeps it and sizes the open
panel to it (8 px clear of the bottom; the gap goes before the panel drops below
260 px, and the work area is a hard ceiling for window, panel and region alike).
Each placement is numbered and only the latest one's answer counts; a placement that
failed (`SetWindowPos` error) reports nothing, and the last confirmed height stays. Placement always asks for
the full canvas, so moving from a short monitor to a tall one gives the full panel back
without a second placement, and the work-area report arrives in the same task that
moved the window, so there is no extra resize mid-animation. Only Windows reports a
height for now; Linux returns `None` and keeps its behaviour.


## Coding-tool usage page (2026-11-29)

The Usage page shows how much of their plans the user's coding tools have used. The numbers
come from files those tools already write, not from bloop's own chats and not from the network:

- **Codex** writes `token_count` events carrying `rate_limits` (`primary`/`secondary` with
  `used_percent`, `window_minutes`, `resets_at`, plus `plan_type`) into
  `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-*.jsonl`. `usage::codex_limits` reads the last MiB of
  the newest files (up to 20) and takes the last such event, so a new session that hasn't
  reported yet falls back to the previous one. Only the `codex` limit id is read (another id,
`premium`, appears with empty windows), and an unreadable file is skipped. A window whose `resets_at` has passed reads as 0 %.
- **Claude Code** writes each reply's `message.usage` into `$CLAUDE_CONFIG_DIR/projects/**/*.jsonl`
  (subagent transcripts included). It stores no limit percentage, so bloop sums tokens over the
  last 5 hours and 7 days, de-duplicating by `(message.id, requestId)` because one reply is logged
  on several lines. Files untouched for a week are skipped. Anthropic's usage endpoint would give
  a percent but needs the user's Claude credentials and a network call, which the no-background-
  network rule rules out.

Reading happens on a blocking worker when the page opens and when Refresh is pressed: no timer,
no file watcher, no new dependency (timestamps are parsed by hand rather than pulling in a date
crate). Only numeric fields are deserialized; transcript text is never kept or written to SQLite.
A full read of this machine's files took about 0.3 s in a release build.


## Companion: reminders, to-dos, notes, habits, focus (2026-11-29)

`bloop::companion` (library, no GUI or OS calls) owns four new tables in the existing SQLite file:
`tasks` (a to-do; with `due` it is a reminder, `fired` once shown), `notes`, `habits` and
`habit_days` (local day numbers, cascade on habit delete). Callers pass unix time and the local
UTC offset (`platform::utc_offset_secs`: `GetTimeZoneInformation` on Windows, `localtime_r` on
Linux), so parsing and day boundaries are tested with fixed clocks and no date crate is added.

Notch quick commands are parsed locally before a prompt is sent (`parse_command`). They never
reach a model, which keeps the "the model is never allowed tools" rule intact: the user's own
typed command is the action, not model output. The grammar is deliberately small and anything
ending in `?` is chat, so ordinary questions aren't swallowed.

Reminders are event-driven: after each load the UI sleeps until the earliest unfired reminder,
capped at 15 minutes so a PC that slept through the due time fires soon after waking (tokio's
timer doesn't count suspended time). A generation counter drops stale sleeps. Due reminders are
marked fired before the reload, so one can't be shown twice; reminders that came due while bloop
was closed fire at the next start. Delivery is a normal peek, so the existing fullscreen and
presentation hiding applies (confirmed as wanted). The focus timer is the same kind of sleep and
only peeks; it does not close apps or block sites (that would be a destructive action needing
approval each time).


## Dictation (2026-11-29)

Speech to text runs on the user's computer with whisper.cpp through `whisper-rs` (pinned
`=0.16.0`). Alternatives considered: a user-run Whisper server (no setup-free path), OpenAI's
transcription API (voice leaves the machine) and Windows voice typing (Microsoft's online service
plus a simulated Win+H). The user chose bundled local Whisper.

- **Build.** whisper.cpp needs CMake and libclang, so it is the optional `dictation` feature:
  `cargo test` still works without a C++ setup, and CI's Windows job builds and tests with it.
  `.cargo/config.toml` sets `GGML_NATIVE=OFF` so release builds target AVX2, not the CI machine's
  CPU. Linux doesn't enable it yet (no capture code there).
- **Model.** Tiny, Base (default) or Small multilingual GGML files, downloaded only when the user
  presses Download, streamed to `<data>/models/*.part`, checked for exact size and a pinned
  SHA-256, then renamed. A model counts as installed when the file has the expected size. The
  model is loaded for each dictation and dropped afterwards, so nothing stays resident while idle.
- **Capture.** WASAPI shared mode on the default microphone with
  `AUTOCONVERTPCM | SRC_DEFAULT_QUALITY`, so Windows delivers 16 kHz mono float directly.
  An event-driven worker thread (100 ms wait so stop is prompt) runs only while recording, which
  is capped at 2 minutes.
- **Shortcuts.** Two more global-hotkey slots (type into the app in front; dictate into bloop's
  prompt). Those slots report press and release, which enables hold-to-talk; a setting switches
  to tap-to-toggle. A release that arrives while the microphone is still opening is remembered.
  Both are off until the first model download, which sets Ctrl+Alt+D and Ctrl+Alt+Shift+D.
- **Output.** The prompt target appends to the notch input and opens the notch. The app target
  types Unicode key events with `SendInput`, so the clipboard is not touched. Typing only goes to
  the window that was in front when the shortcut was pressed. bloop first waits for Ctrl, Alt,
  Shift and Windows to be let go so the text can't trigger shortcuts. If typing isn't possible,
  the text goes to the clipboard. This is the user's own speech typed at their request, not model
  output, so the "no tools for the model" rule is unaffected.
- **Feedback.** A new presence event, `Pin`, keeps "Listening…" or "Transcribing…" in the pill
  until it's released.


## Media and volume in the notch (2026-11-30)

`platform.rs` runs one `bloop-media` thread (COM multithreaded) that holds Windows'
`GlobalSystemMediaTransportControlsSessionManager`. Session events (`CurrentSessionChanged`, and
the current session's `PlaybackInfoChanged` and `MediaPropertiesChanged`) only send the thread a
wake-up; the thread re-reads title, artist, play state and enabled buttons, re-subscribes when
the current session changes, and sends `Event::Media` only when something differs. UI controls
(play/pause, next, previous, volume, mute) go through the same channel, so all WinRT and COM
calls stay on that thread, and the WinRT calls block with `IAsyncOperation::join` there. The
master volume uses `IAudioEndpointVolume`. It is re-read when the panel opens and after each
change; there's no volume-change callback, which would need the COM `implement` machinery.
Album art is left out because it would need iced's `image` feature. The icon font gained mic,
play, pause, skip, volume and ear glyphs, re-cut from lucide-static 1.61.0 with fonttools.

The notch also gained a mic button (dictate into the prompt). Dictation's first use opens the
Dictation page to download a model, rather than registering global shortcuts by default.


## "Hey bloop" (2026-11-30)

Opt-in (`wake_word`, default off) because an open microphone conflicts with "minimal CPU while
idle"; the costs are measured and shown on the README.

- **Listener** (`platform::Listener`): the dictation capture code, refactored to stream into a
  callback, feeds `dictation::Vad`, an energy detector with an adaptive noise floor, 90 ms to
  start, 300 ms pre-roll and 700 ms hangover. Speech bursts go to a channel. While paused, the
  thread parks with the microphone closed (the Windows indicator goes out); the UI unparks it.
- **Wake thread** (`ui/wake.rs`; *changed 2026-12-02, see "Bloop's voice overlay"*): keeps
  the Fast (tiny) model loaded, ignores bursts over
  4 s, and transcribes the rest on 2 threads with the initial prompt "Hey bloop." (without it,
  the tiny model hears "Hey Blue"). `dictation::wake_match` accepts a greeting (hey, hi, okay…)
  plus a short word starting with "bl", optionally after one filler word. A bare wake waits
  8 s for the next burst as the request.
- **Safety.** A request never reaches a model by itself, since a false wake would send room
  conversation to a cloud provider. `companion::parse_command` matches run locally; anything else
  fills the prompt and opens the notch. *Changed 2026-12-02: see "Bloop's voice overlay".*
- **Pausing.** In fullscreen or on the lock screen (presence hidden), while dictating, and while
  a media session is playing (lyrics; *dropped 2026-12-02*). The start/stop check rides the existing 2 s fullscreen
  poll, so it adds no timer of its own.
- Considered: openWakeWord or Porcupine (a new ONNX runtime or a proprietary key), and keeping
  Whisper running on everything (CPU). The VAD gate plus tiny Whisper reuses what dictation
  already ships.
- **Why only Fast for the wake pass.** Measured: Balanced (base), primed with "Hey bloop.",
  wrote "Remind me at 6 to call Sam." for a clip that began "Hey bloop", leaving out the primed
  phrase, so it never woke. It also took 1.5 s per burst and 157 MB. Tiny kept the phrase on
  every clip, so the wake pass is pinned to it and the switch offers its download.
- Spoken times: tiny writes "6:30 p.m." as "630 pm". `parse_clock` accepts 3–4 digit times only
  when am/pm follows. `merge_meridiem` joins a separate am/pm word onto the clock, and
  `wake_match` returns the request as heard instead of rebuilding it from words.

**Wake accuracy (2026-12-04).** The wake pass now uses unprompted Fast Whisper
transcripts. The old spelling prompt turned nearby names into "Bloop", and accepting
every short "bl" word admitted unrelated speech. The matcher accepts a bounded set
of spellings and close transcriptions. The adaptive voice detector can open on 60 ms
of speech at an RMS floor of 0.003, which retains quieter first syllables for Whisper.

## Live activities and the dictation bubble (2026-12-01)

The compact notch now works like a phone's dynamic island: a wing on each side of the words
(`ui/live.rs`). Dictation shows an orange mic orb and voice bars. A tagged notification shows
a tinted icon tile. Music shows the mascot and an equalizer. Plain peeks keep the mascot pill.

- **Notices.** `Event::Peek` still carries only text, so `presence.rs` is unchanged. Instead,
  `Island::notify` and `pin_notice` remember the last six messages with their `live::Notice`,
  and the pill looks the visible message up. A queued peek keeps its tag.
- **Mic level.** `platform::MicLevel` is an `AtomicU32` holding the f32 RMS of each capture
  packet. The UI reads it on its 33 ms animation tick and smooths it (fast attack, slow
  release). Nothing new polls: ticks run only while dictating, or while music plays and the
  pill or panel is showing. Reduce motion keeps the shapes still, but the bars still follow
  the voice.
- **The bubble.** When dictating into another app, a third Iced window (92 × 34, created on
  first use, then hidden and reused) sits under that app's text caret. The caret position comes
  from `GetGUIThreadInfo` and `ClientToScreen`. Chromium, Electron and UWP apps often report no
  caret, so the bubble then sits beside the mouse pointer. It must never become the foreground
  window, because `type_text` refuses when the foreground changed. So Iced creates it hidden
  (`visible: false`, so Iced never calls `set_visible`). `platform::prepare_bubble` adds
  `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`, and `show_bubble` places it with
  `SWP_NOACTIVATE | SWP_SHOWWINDOW`. Its round ends are a window region, as with the notch,
  because the DX12 swapchain is opaque. Not `WS_EX_LAYERED`, which breaks flip-model
  presentation.
- Considered: swapping the system cursor for an animated one (`SetSystemCursor`). It would
  change the cursor for every app and stay changed if bloop crashed, so it was rejected.

## Slides and weather (2026-12-01)

Clicking the hover pill now opens a compact panel with three slides (`ui/slides.rs`) instead
of the chat: Now (clock, date, next reminder or focus, optional weather), Music (the Now
Playing card) and Controls. The chat is still the full-size panel. It opens from the shortcut,
"Hey bloop", dictation into the prompt, the slides' chat button, or a click on a peek about a
reply. A click on a reminder or focus peek opens the slides.

- Presence is unchanged: both panels are `State::Open`. `slides::Panel` picks the content,
  and `size_for(Shape::Expanded)` picks the size. That is the pill's width + 140 by 208 for
  the slides, and the chat panel as before. Switching panels while open retargets the same
  spring and re-cuts the region.
- The clock ticks once a second only while the Now slide is open. Nothing ticks while the
  notch is closed.

- **Weather is a new network connection,** so it is opt-in (off by default) and listed on
  the privacy page. The user chose approximate location from the IP address over typing a
  city. `weather::locate` asks ipapi.co once, when weather is turned on or on Refresh
  location, and the place is saved in the config. `weather::current` asks Open-Meteo, with
  coordinates rounded to two decimals, only when the Now slide is showing and the last
  reading is older than 30 minutes. No background polling, no key. Replies are capped at
  16 KB and parsed into numbers; the city has control characters stripped.
- Considered: Windows' location API (precise but needs a permission prompt and WinRT
  plumbing); a typed city with Open-Meteo's geocoder (one service fewer, more typing).
- Debug builds accept `BLOOP_DEBUG_SLIDE=<n>` to open a slide at start, for screenshots
  without simulated input.

### Notch lab layout and motion (2026-12-04)

The redesigned slides use a tab bar and inset surfaces inside the 252 px home panel.
The panel is 160 px wider than the pill and respects the work-area cap. The spring
uses the closed-form critically damped solution so frame spacing does not change
its trajectory. Both dimensions gate the expanded content reveal. The fixed native
canvas, click-through region and reduce-motion snap still use the same drawn geometry.

## Bloop's voice overlay (2026-12-02)

The user asked for "Hey bloop" requests to be answered by Bloop in an overlay under the notch
(`ui/talk.rs`). He listens, repeats what he heard and thinks. Then he talks, with the reply in a
speech bubble, and reacts (happy, laughing or mad) when it's done.

- **Auto-send replaces "press Enter".** This reverses the 2026-11-30 safety rule. The guard is
  now a cancel window: the heard request shows for `talk::SEND_AFTER` (1.4 s) with a Cancel
  button, then goes to the chat's model. The user chose this over sending only to local
  models or keeping Enter. Quick commands still run locally and never reach a model.
- **When it isn't sent.** With an attachment or an edit in progress, the request fills the
  prompt as before. A draft in the prompt is kept. The request goes through `send_prompt` like
  a typed one, so the profile, destination and validation checks apply. If one of them stops
  it, Bloop says why.
- **Its own window.** Borderless, always on top and `WS_EX_NOACTIVATE`, hidden and reused like
  the dictation bubble, so the app in front keeps the keyboard. It is placed from the notch
  window's real screen rect (`platform::window_origin`, then `platform::show_under`), so it
  follows the notch's monitor and position. Its window region is a rounded rectangle
  (`talk::rounded_outline`), because `platform::shape` takes a single polygon.
- **Event-driven.** The cancel window and the auto-dismiss are one-shot timers tagged with a
  generation counter, so cancelling just bumps the counter. Animation ticks run only while the
  overlay is up, and the switch from Replying to Done is checked on those ticks.
- **Long replies.** The bubble is a fixed size and shows the end of the reply as plain text
  (Markdown markers dropped, anchored to the bottom). Clicking it opens the chat with the whole
  reply, since a window that never activates can't be relied on to scroll.
- **The toggle fetches the model.** Switching "Hey bloop" on without the Fast model now
  downloads it and says so on the notch. Before, the only hint was on the Dictation page, so
  switching it on from the Controls slide did nothing visible.
- Windows only, like the listener. On Linux the overlay window is made but never placed or
  shown.

### Why it never woke, and the fix (2026-12-02)

On the user's machine "Hey bloop" never heard anything, for two reasons:

- **Media paused the listener.** Any media session counts, a browser tab included. Brave
  reported Playing for a YouTube tab, so the microphone stayed closed, and nothing said so.
  Windows' microphone history had no entry for bloop at all.
- **Long bursts were dropped.** The listener's voice detector cut speech at 15 s, and the
  wake thread skipped any burst over 4 s, so a request said in one breath ("Hey bloop, can
  you explain what a monad is in simple terms?", about 7 s) was thrown away. Talk over
  music never pauses, so it was always dropped too. The opt-in test used a 4 s detector,
  unlike the listener, which is why it missed this.

The fix:

- The detector now cuts sound at `dictation::WAKE_CHUNK_SECS` (4 s).
- `dictation::Waker` makes the per-burst decisions. It is a small state machine with the
  transcriber passed in, so it can be tested without a model:
  - A piece cut at full length means sound that hasn't paused. There the wake phrase may
    appear anywhere (`wake_find`), and the request is collected over the following pieces
    until a pause or the 8 s wait.
  - A burst that began after a pause still has to start with the wake phrase.
- Media no longer pauses the listener. A wake pauses the media (`MediaControl::Pause`), and
  hiding the overlay plays it again, but only if Bloop paused it. The user asked for this.
- Cost: while loud sound continues, one tiny-model pass runs per 4 s piece (about 0.7 s on 2
  threads). A quiet room is unchanged.
- The overlay lost its dark card: a round badge for Bloop and a separate speech bubble. The
  window region is the union of the two (`platform::shape_many`, since `shape` takes a
  single polygon).

### Island feel: bounce, borderless tiles, sliding tabs (2026-12-09)

The user said the notch still did not feel like macOS and had no micro-animations.
- **Bounce on open.** `Spring` takes a damping ratio and uses the closed-form underdamped
  solution, so frame spacing still does not change the trajectory. Growing uses
  `Feel::bounce()` (0.72–0.8, a 1–5 % overshoot). Shrinking stays critically damped,
  so the notch never springs back out of the bezel. The window is `OVERSHOOT_ROOM`
  (24 px) wider and taller than the widest panel, and `size()` is clamped to the
  canvas, so the overshoot is never clipped flat.
- **Island shapes.** The open corner radius grows to about 36 px. The dark fill is pure
  black. The tiles inside are borderless rounded surfaces instead of outlined shadcn
  cards.
- **Micro-animations.** The selected tab is a pill that springs between tabs, and the
  labels brighten as it arrives. A new slide slides 28 px in from its side and fades in.
  Both run on the same redraw-synced frames as the notch, only while they move, and
  reduce motion snaps them.
- **Type.** The notch uses Segoe UI Variable, the closest system face to SF. It
  ships with Windows 11. Windows 10 and Linux fall back to the default sans. Iced matches
  the family name inside the font file, which is "Segoe UI Variable"; the "Segoe UI
  Variable Text" name that Windows shows finds nothing (fixed 2026-12-28). The engine also
  takes the family only at an exact weight, and this one variable file is listed at 400, so
  `style::load_weights` lists it again at 600 and 700 at startup.

- **Long titles (2026-12-28).** Iced 0.14 can wrap or cut text but not shorten it, so
  `ui::ellipsis` measures the line at layout and ends it in "…". It can reserve room for
  what follows in a row, which keeps the equalizer beside a long song title.
- **Weather symbols (2026-12-28).** They are drawn in one colour from Segoe UI Symbol. The
  text engine (swash) drops the last row or column of pixels of a colour emoji, which took
  the bottom outline off the cloud at any size.

### Animated hover and press (2026-12-09)

Iced swaps a button's style the instant the pointer arrives. `ui::glow` wraps a button
in a small custom widget instead (this needs iced's `advanced` feature, which adds no
dependency). On hover it fades in a soft highlight, at about 16/s. On a press the
highlight deepens and the button shrinks 4 %, quickly on the way down and slower on the
way back. Each glow keeps its state in the widget tree and asks for redraws only while
it moves. Buttons inside a glow use `style::btn_calm`, which keeps the resting look, so
the hover doesn't jump first. Reduce motion jumps straight to the end.

The chat panel lost its divider. The prompt is a filled capsule with a round send
button, the model and context chips are filled capsules (the model name ends in "…"
rather than being cut mid-word), and the bubbles are rounder.


### Now playing: art, position and motion (2026-12-09)

The Music slide and the chat's media card now look and move like a phone's now-playing.

- **Album art, event-driven.** The media thread reads the GSMTC thumbnail only when the
  session's `MediaPropertiesChanged` fires or the current session changes, never on a
  timer or on a Refresh. Windows' own decoders (`Windows.Graphics.Imaging`
  `BitmapDecoder`, on the media thread) scale it so the longer side is at most 192 px and
  hand back RGBA. Streams over 4 MiB or sources over 4096 px a side are skipped. The UI
  turns each picture into one `image::Handle`, keyed by a hash of the pixels, so it is
  uploaded once per picture, not once per report. Without art the equalizer tile stays.
- **Why `image-without-codecs`, not `image`.** Iced's image widget needs the `image`
  feature family. Plain `image` turns on every codec of the `image` crate.
  `image-without-codecs` keeps the widget and the `image` crate with no codecs (plus
  `kamadak-exif`, which iced's raster path always pulls in). Nothing in bloop decodes a
  file with it: pixels arrive decoded, so the art is never decoded on the render thread
  and a huge image can't stall a frame. Linux reports no media, so it never shows art.
  The `windows` crate gains the `Graphics_Imaging` and `Storage_Streams` features, which
  are bindings, not new crates.
- **Position.** GSMTC's timeline (start, end, position, last-updated time) is read on
  `TimelinePropertiesChanged`, along with the playback rate and whether seeking is
  allowed. The platform keeps the raw report, so an unchanged session still sends
  nothing new. Nor does a position the UI has already extrapolated to within a second
  (`Reporter`, `worth_reporting`), so players that repeat it every few seconds don't redraw a closed
  notch. Media reports aren't activity either: Bloop can nap while music plays. The UI anchors the reported position to its own clock and extrapolates
  while playing (`media::elapsed`). A one-second `time::every` runs only while the Music
  slide shows a playing track with a length and nothing is being dragged, and it only
  asks for a redraw. The chat card's bar moves only when the chat redraws anyway.
- **Seek.** When the session allows it, the bar is a slim slider. Releasing a drag or a
  click sends `MediaControl::Seek` (`TryChangePlaybackPositionAsync`, relative to the
  timeline's start) and shows the new position at once. Otherwise it is a progress bar.
  Iced's slider reports no release for the arrow keys or Ctrl + wheel, so a seek that
  hasn't moved for half a second is sent too, even while the button is still held. Closing
  the notch or a new track drops an unfinished seek.
- **Motion.** Three springs in `media::Fx`: the play/pause glyphs cross-fade and scale
  into each other, skip next/previous kicks the title about 10 px that way and springs
  back, and the mute glyph cross-fades while the volume fill dims. They step on the
  notch's redraw-synced frames (`Island::moving`), only while they move, and snap under
  reduce motion or while the notch is closed. Transport and mute buttons use the glow.
- **Equalizers.** `media::LiveBars` is a canvas that animates itself: while live it asks
  for a redraw every 33 ms and reads its own clock, so the view is not rebuilt for it.
  It is live only on the Music slide while music plays and motion is on
  (`music_eq_live`). The chat card's bars stay still, as before.
- **Sliders.** `style::slim_slider`: a 4 px rounded rail filled up to the value, no knob
  at rest; under the pointer the rail thickens to 6 px and a small knob appears.

**Network.** bloop makes no request for the art. A media app hands GSMTC a stream
reference. Browsers and Spotify supply the image bytes. If an app instead hands Windows a
web URL, opening that reference could fetch it. This has not been seen, and bloop
cannot tell the two apart.
### Theme crossfade (2026-12-09)

Switching between light and dark used to swap every colour in one frame. Now the drawn
theme is a spring, `Island::theme_mix`, in percent (0 dark, 100 light). It is critically
damped with stiffness 300: the colours are 95 % of the way after about 0.27 s, the
spring snaps to rest at about 0.43 s, and it can reverse mid-way.
- **Lazy target.** `Island::update` wraps the real handler and then calls `sync_theme`,
  which points the spring at the chosen theme. Every way the theme changes is covered:
  the toggle, Settings, setup, and a "Follow Windows" change picked up from the OS. No
  call site has to remember to start the fade. The saved theme at startup (`Loaded`)
  snaps, so launching never fades.
- **Frames only while it moves.** `moving()` includes the crossfade, so it uses the
  notch's redraw-synced frames and stops when the spring snaps. Reduce motion jumps
  straight to the end without asking for a frame.
- **Colours blend, booleans flip halfway.** `Tokens::lerp` blends every token, and the
  ends return the exact `Tokens::new` values. `tokens()`, the notch fill, `surface()`,
  `raised()`, the light theme's outline (its alpha fades), the glow tint, the accent
  swatches and the iced palette all use the blend, so the Settings window fades too.
  `light()` is now "the drawn theme is at least half light". It is used for glyphs and
  the base iced palette. `light_target()` is the chosen theme, used by the toggle and the
  setup preview. `style::chip` and `chip_select` take a fill colour instead of a flag.
- **Toggle micro-animation.** Iced text can't rotate. Instead the sun or moon glyph
  shrinks to 45 % halfway through the fade, swaps there, and grows back. It sits in a
  fixed box, at rest too, so the button doesn't move (`icon_glyph`). This happens in
  the header button and in the Controls tile. The toggle already made Bloop smile
  (`Mood::Happy`, whose eyes ignore a blink). A change from Settings or from Windows now
  makes him blink.
- **Limitation.** "Follow Windows" still reads the OS theme only when the panel opens. It
  doesn't listen for `WM_SETTINGCHANGE`. When the OS theme has changed, the panel now
  fades to it as it opens instead of snapping.
### Chat micro-animations (2026-12-09)

The chat now moves the way a phone's messages app does. Here is what animates:
- **Send button.** It springs in, with a little overshoot, once there is something to
  send, and leaves without one when the field empties. It pops into Stop while a reply
  streams and pops back after.
- **Sent message.** The new bubble rises 16 px from the composer side, growing from
  96 % and fading in. The text it came from lifts 8 px out of the field and fades.
- **Waiting.** Three dots wave in turn until the first word arrives.
- **Reply.** It fades up 10 px as it starts, then the typewriter carries on as before.
- **Errors and stops.** A failed or stopped reply shakes about 6 px from side to side.
- **Copying.** The copy button pops to a check for 1.2 s, then back.

Where the state lives and why:
- The springs live in the app (`ui::chat_motion`), not in widget tree state. A tree
  diffs by position, so a Retry, the oldest turn dropping off, or a chat switch would
  hand the state to the wrong message or play it again.
- The app starts each effect from an event: a send, the first text of a reply, an
  error or Stop, a copy. Never from `view`.
- Each effect is keyed by chat id and turn index and is dropped once it settles, so it
  plays once.
- Starting or opening a chat drops every effect.
- Quit and other internal cancels don't shake. Only the Stop button and a failed reply
  do.
- Retry keeps the same bubble still, and only the new reply rises.
- The send button's target is derived from the app state after every update, so the
  many paths that change the field (typing, recall, suggestions, edit, commands,
  attachments) all agree.

How the frames are driven:
- The springs step on the existing redraw-synced `Message::Frame`, which runs only while
  `Island::moving()` is true. Nothing ticks once they settle.
- The dots don't add frames. They are a pure function of `self.now`, which the mascot's
  33 ms tick already advances while Bloop is thinking.
- The copy check expires with a one-shot sleep tagged with a generation, so a later copy
  isn't cleared early.
- Under reduce motion every effect is at its end at once, and the dots stand still.

`ui::appear` is a stateless draw-only wrapper:
- It translates and scales with `with_transformation`, so layout never changes. The
  `follow` and scroll logic are untouched, and hit-testing stays put.
- Iced has no group opacity, so a fade is a veil: a quad in the colour of the surface
  underneath, drawn in its own layer. Within one layer Iced draws quads before text, so
  a veil in the same layer would leave the text showing.
- A layer inside a scrollable isn't clipped by the scrollable, so each clip meets the
  draw viewport. A rising item is clipped to its own bounds plus the gap below it.
- At rest the content draws directly, with no layers.
- The composer is always a `stack![input, ghost]`, so the field keeps its focus when the
  ghost text comes and goes. While the ghost is there the placeholder is empty.

Some limits and side effects:
- When the send button is hidden it takes no pointer, tooltip or click.
- The dots are one line tall, so the first word doesn't shift the chat.
- The copy button isn't a true crossfade: the new icon pops in and the old one is gone
  at once.
- Code blocks' "Copied" also clears after 1.2 s. It used to stay until the next copy.
### Micro-animations everywhere (2026-12-09)

Every clickable control now moves on hover and press, not only the notch's. All of it
is the same pattern as `ui::glow`: a small custom widget keeps its animation in the
widget tree, eases toward a goal on each `RedrawRequested`, asks for the next redraw
only while unsettled, and snaps when reduce motion is on. Nothing ticks at idle, and
none of it touches the notch's `Message::Frame` loop.

- **Buttons.** `Island::button` and a new `Island::pressable` return `glow::Pressable`,
  a builder that keeps `on_press`/`on_press_maybe` chaining and becomes a glowing
  element. The tint depends on the variant (`glow::Tint::for_variant`): filled buttons
  (Primary, Destructive) fade toward the page background at 1.5× strength, which is what
  the old instant hover did with `mix(primary, background)`, so a white button darkens on
  dark and a black or accent one lightens on light; chrome fades toward the text colour;
  Bare buttons (the mascot, swatches) only dip and shrink. A glow now reads the wrapped
  widget's cursor: a disabled button (arrow, not hand) neither glows nor dips.
- **Switches.** Iced's toggler draws the knob straight from its value, so no wrapper can
  move it. `ui::switch` is a replacement with the same layout (16 px track, 8 px gap,
  label), behaviour (a press anywhere on it flips it) and colours (taken from
  `toggler::default`, interpolated), whose knob springs across. A switch that inherits
  another's place in the tree (a page change) starts at its own value instead of sliding.
- **Focus rings.** `ui::focus` wraps an input whose style keeps the resting border
  (`style::input_calm`, `editor_calm`), asks the input whether it has focus through
  iced's own `Focusable` operation, and draws the ring colour over the border with an
  eased opacity. It works for `text_input` and `text_editor`.
- **Tooltips.** Iced's tooltip overlay receives no events, so its bubble can't time
  itself. `ui::tip` wraps the tooltip in a timer that mirrors its delay and shares an
  opacity with the bubble through an `Rc<Cell<f32>>`; the bubble draws its own card and
  text at that opacity (iced 0.14 has no layer opacity) and rises 4 px into place.
- **App window pages.** `ui::page` is keyed by the page shown. A new page starts 14 px
  low and springs up under a veil of the window background, as a draw-time transform
  clipped to the page, so nothing re-lays out per frame.
- **Pill swell.** The hovered compact pill springs 6 px wider and 2 px taller, through the
  existing size spring (`Island::target_size`; `size_for` is unchanged). It swells only
  while the pointer is inside, so it settles back as soon as the pointer leaves, before
  the leave delay ends. Peek and Hover share a shape, so `present_at` also retargets when
  the swell changes. `content_rect` grows with the swell and the pill's padding grows by
  the same amount on the side that grew (both sides when centred, the inner side at a
  screen edge), so the words don't move and every pixel of the swollen pill takes the
  click. The region is re-cut from the drawn size as before, and the voice bubble keeps
  its gap below the swollen pill.
- **Selects.** The settings pick-lists (provider, model, default profile, setup's
  choice) keep a calm `style::select` and glow like buttons; the menu still opens through
  the glow's overlay. The dictation page's two pick-lists use iced's default style and
  were left as they were.

Left as they were, on purpose: the chat view's suggestions and greeter, the composer and
the media controls (another branch is reworking those), though the composer's filled
send and stop buttons go through the shared `icon_action` and so now tint toward the
background like other filled buttons; the reply renderer's copy button
(`rich.rs`); and the checkbox's check mark, which still flips at once (its rows glow and
dip). The eyes don't glance toward the pointer: the notch doesn't track the cursor's
position, and adding a cursor-move listener for it wasn't worth the events.
