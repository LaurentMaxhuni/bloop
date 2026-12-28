# MVP verification — 2026-11-06

Windows x64, Rust 1.97.1, Iced 0.14, native MSVC toolchain.

Passed on final source:
- `cargo fmt --check`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test`: 19 passed (10 library, 5 UI state, 4 real HTTP transport tests).
- `cargo build --release`

An independent source review found nullable tool fields being rejected and saves
that could exceed reload limits. Both received failing regression tests and fixes;
the complete suite then passed. Shutdown, animation, stale-request handling, and
saved-chat clearing are also covered by state tests.

Real Windows UI checks: compact and expanded transparency, stable cursor redraw,
default and configured global shortcuts, dark/light theme, settings layout, token
streaming from a labeled local fixture, Stop, history/theme restoration after
restart, and quit through settings and Alt+F4. Fixture used isolated local data;
no real conversation was sent to a cloud service. No local model server was running,
so actual inference quality and model-specific compatibility remain unverified.
The tray message loop initialized without errors; tray menu selection itself has
not been manually exercised.

Performance observations (single process, external inference excluded):

| Build / state | Working set | Private bytes | Observation |
| --- | --- | --- | --- |
| Initial tiny-skia | ~34 MiB | ~11 MiB | Transparent partial redraw failed; rejected |
| All GPU backends, compact | 187.13 MiB | 200.58 MiB | 93.75 ms CPU over 8.05 s |
| DirectX-only final release, compact | 100.52 MiB | 107.16 MiB | 0 ms CPU delta over 8.07 s |

Final release executable: 14.28 MiB. Final sample used normal default settings,
20 process threads (including graphics-driver threads), and no backend override.
Tokio is explicitly limited to two async workers and two blocking workers.
These short samples are observations, not guarantees or a full profiling study.
Working-set and private-memory metrics differ; neither includes dedicated GPU VRAM.
The sub-50 MB target is not achieved. Startup latency, 60 FPS cadence, GPU energy
use, and mixed-DPI/multi-monitor hotplug behavior have not been benchmarked.

Known scope limits: Windows/DirectX 12 only; primary-monitor anchoring; incomplete
screen-reader integration; one stored conversation and one instance per data
directory; no OS tools or autonomous agent loop. Phase 3 remains separate work.

Sandboxed MSVC archive writes and network access were blocked. Cargo dependency
fetches, native builds/tests, and interactive launches were run with approved
environment access. No changes to global Rust, Git, or Windows configuration.

## Windows memory and idle CPU (2026-11-20)

Release builds on Windows x64 (build 26300, Rust 1.97.1, Iced 0.14, wgpu 27 and
DirectX 12). The control was `1425657` and the candidate was `e98dd60`. Both profiles used fresh
`BLOOP_DATA_DIR` directories and excluded the installed process and fixture from all
samples. Temporary instrumentation was applied to separate source copies and built
with `cargo build --release --locked --offline --bin bloop --example stream_fixture`.

- Enter the real Iced daemon in background mode before the single-instance and
  autostart code. Disable tray and shortcut registration, external open requests,
  ChatGPT account loading, and update checks. Ignore OS focus and cursor events in
  the scratch instance to keep the scripted presence state deterministic.
- Start `examples/stream_fixture.rs` on `127.0.0.1:11634`, with `onboarded = true`
  and `auto_update = false`. For the long workload, send 192 paragraphs, one
  NDJSON delta every 22 ms, followed by `done: true`. Each delta has an indexed
  Markdown heading and a paragraph exercising bold, emphasis and line wrapping.
  Each finished answer contains 54,610 bytes. The fixture starts with an empty
  history and performs no inference.

  ```rust
  format!(
      "### Local fixture section {i}\n\n\
       Bloop is receiving a long deterministic reply over localhost. \
       **Bold text**, _emphasis_, and inline code exercise the chat layout. \
       The fixture repeats text and never calls a model. \
       This paragraph keeps the line wrapping and paragraph measurement realistic.\n\n"
  )
  ```

- Pause background startup before opening the notch to collect a reading with no
  surface. Open the notch, expand with `Toggle`, collapse and open the app window,
  expand again and send the fixture prompt. Wait for the stream and text reveal
  to complete. Dismiss the notch, wait one second for the animation, and issue
  `CloseRequested` for the app window. Repeat the open/reply/close sequence, then
  expand and collapse the notch twice with the same two saved replies. Dispatch
  Iced messages directly. No keyboard or mouse simulation is used.
- Read `WorkingSet64`, `PrivateMemorySize64`, `TotalProcessorTime` and thread
  count from `System.Diagnostics.Process` for the scratch PID. Refresh about
  every 850 ms. Report the median after the first second and before the seventh
  second of each marked phase (seven samples per phase). The memory columns use MiB and
  exclude dedicated GPU VRAM. Enable `BLOOP_FRAME_LOG` for frame cadence.
  Mark the phases at approximately 8, 25, 38, 51, 73, 87, 118, 132 and 146 seconds.
  Read the scratch process handle at launch to capture its exit code.

| State | Control working set | Control private | Final working set | Final private |
| --- | ---: | ---: | ---: | ---: |
| Before the first surface | 16.31 | 5.21 | 16.29 | 5.18 |
| Idle, collapsed | 117.28 | 123.32 | 117.42 | 123.15 |
| Notch expanded | 125.33 | 130.69 | 125.15 | 130.60 |
| App window open, notch collapsed | 129.05 | 134.28 | 128.73 | 134.12 |
| Long reply complete, both windows open | 156.45 | 169.36 | 156.25 | 169.45 |
| App window closed, notch collapsed | 144.06 | 158.52 | 141.16 | 152.02 |
| After reopening, replying and closing again | 151.06 | 164.47 | 150.13 | 161.07 |
| After another expand/collapse | 152.86 | 167.89 | 153.64 | 169.75 |
| After the next expand/collapse | 153.20 | 168.24 | 153.54 | 167.49 |

After the first idle app close, the final build used 2.90 MiB less working set
and 6.50 MiB less private memory. The second close saved 0.93 and 3.40 MiB,
respectively. Both `HeapOptimizeResources` calls succeeded and took under 0.8 ms
on the executor. Subsequent expands reused memory. Private bytes varied across
the two expand/collapse cycles with the same history. This sample covers two
replies and two further cycles. [Windows heap optimization API](https://learn.microsoft.com/windows/win32/api/heapapi/nf-heapapi-heapsetinformation)

Both builds recorded 0 ms of process CPU time over about 5.2 seconds of the
first idle sample. From launch through the settled collapsed marker, the
control handled 28 mascot ticks and six blink messages, and the final build
handled zero. The first expand recorded median frame intervals of 2.81 ms
and 2.83 ms. Both scratch processes exited with code 0.

The renderer startup delta includes DX12 and driver initialization, a shared
device and queue, and the first swapchain and renderer. It added about 101 MiB
of working set in each run. The 50 MB target remains open. The pre-surface phase
includes SQLite loading and the text editor's initialized font system. Iced's
`WindowManager` removes the app renderer, surface and widget caches on close. It
keeps the compositor for the notch. Iced already requests one frame of maximum
latency (two DX12 buffers). At 1× scale and four bytes per pixel, the raw buffer
pair is about 2.66 MiB for the 600×580 notch or 4.26 MiB for the 900×620 app window,
before GPU allocation overhead. These are raw texture sizes kept separate from
the process counters.

At the first repeat cycle, a separate `GPU Process Memory` counter snapshot for
the control PID reported 44.64 MiB dedicated and 48.32 MiB shared across its
adapter instances. Those are separate GPU accounting figures.

Iced's shared color and mask atlases start at 256×256 and can grow with glyph
use. The font database indexes system fonts and caches faces used for shaping.
Bloop uses a roughly 10 KiB icon font and draws the mascot from paths, with no
large mascot bitmap. Saved turns and parsed replies are retained for the active
chat. The process counters combine driver, glyph, parser and stack memory.
Tokio still starts two async workers and allows four blocking workers
for the CLI pipe path.

`cargo fmt --check`, `cargo clippy --offline --all-targets -- -D warnings`, and
`cargo test --offline` passed. The full suite ran in the normal Windows session
because the sandbox's logon token could not access the credential test vault.
343 passed and five existing tests remained ignored.

- Each search edit previously started a new SQLite scan before the generation check
  could reject stale results. State tests cover debounce, clearing the field and
  the single-scan limit. A 102-chat database test checks newest-first ordering,
  the 100-result cap and access to the complete unfiltered list.
- A busy peek's old deadline kept the 50 ms timer alive. A state test reproduces
  the expired deadline, then checks that the pinned peek has no scheduled wakeup
  and that completion starts a new expiry. A separate test covers the mascot
  clock with the notch collapsed, a dashboard open and a pending reply reveal.
- A close-event test covers scheduling heap reclamation only when the notch is
  idle. The scratch release trace measures the actual Windows heap calls.

## Windows software renderer (2026-11-21)

One release run per backend on Windows x64 build 26300 with Rust 1.97.1,
Iced 0.14, and an NVIDIA GeForce RTX 4070 Ti SUPER. Both runs used the same
binary built from a temporary source copy with
`cargo build --release --locked --offline --bin bloop --example stream_fixture`.
The default run left the renderer overrides unset and logged `Dx12` as the
selected backend. The software run set only `BLOOP_RENDERER=software`.
The DX12 modules were present only in the default process.

The scratch daemon followed the preceding procedure with fresh data
directories and Iced messages. It skipped single-instance handling, the tray,
global shortcuts, autostart, external launch requests, and ChatGPT account
loading. Auto-update was off. The fixture served 192 Markdown paragraphs at
22 ms per delta on loopback. Both runs completed and revealed 55,378 bytes
of reply text and exited with code 0. The installed instance and the fixture
were excluded from the counters.

Working set and private bytes are medians in MiB. CPU is the process
`TotalProcessorTime` delta over the indicated sampled wall time. The idle
rows use seven samples roughly 850 ms apart, from seconds one through seven.
The streaming row uses four samples after the first second and before
stream completion. Each complete stream took about 4.37 seconds. The
animation row pools samples spaced about 50 ms apart during four expands
and four collapses and sums CPU deltas and wall time within those transitions. Memory counters
exclude dedicated VRAM.

| State | DX12 working set | DX12 private | DX12 CPU / wall | Tiny-skia working set | Tiny-skia private | Tiny-skia CPU / wall |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Before creating a surface | 15.86 | 5.25 | 0 ms / 5.17 s | 15.87 | 5.13 | 0 ms / 5.10 s |
| Idle, collapsed | 104.68 | 122.80 | 0 ms / 5.07 s | 23.55 | 7.64 | 0 ms / 5.11 s |
| Expand and collapse animations | 119.83 | 134.49 | 1,453 ms / 3.85 s | 28.53 | 8.91 | 3,359 ms / 3.83 s |
| Reply streaming, both windows open | 139.79 | 154.09 | 406 ms / 2.54 s | 42.19 | 21.39 | 1,109 ms / 2.54 s |

`BLOOP_FRAME_LOG` recorded median intervals of 2.76–2.81 ms per transition
on DX12. Tiny-skia recorded 5.12–5.31 ms on expands and 0.19–0.23 ms on
collapses. The latter reflects 1,184–1,340 Iced frame callbacks in each
roughly half-second collapse.

A separate visual run for each backend used a solid backdrop at 100% scale.
Tiny-skia drew the 5 px sliver, the rounded compact pill with two eyes and
peek text, the expanded panel, and the streaming and completed Markdown
reply without visible trails in the captured frames. The region reported
by `GetWindowRgn` contained the center in each state. `WindowFromPoint`
selected the notch at the center and the visible backdrop at a cut-out
corner within the same bounding rectangle. The first visual pass had
foreground overlap, so the comparison placed the scratch notch immediately
above its backdrop before each capture. Physical cursor redraw and mixed-DPI
behavior remain unverified.

Keep DX12 as the default and leave tiny-skia available for memory-constrained
Windows setups. Tiny-skia saved 81.13 MiB of working set and 115.16 MiB of
private memory at rest with the same measured idle CPU. It used 2.3 times
the process CPU during animation and 2.7 times while streaming, with a burst
of frame callbacks during each collapse.

`cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` passed
on Windows. `cargo test` passed 385 tests with five ignored.
Cargo resolved the same Linux x64 feature tree as before the opt-in
(`258f402`). Linux runtime rendering was outside this Windows measurement.

## Retained transcript memory (2026-11-20 to 2026-11-21)

Control `dbdf1fa` and the final build used the nine states above in fresh,
isolated Windows release runs. The loopback fixture sent 192 Markdown chunks
and returned 55,378 bytes per reply. Both runs used reduced motion and drove
presence directly through Iced messages. They suppressed ambient focus, Escape,
cursor and fullscreen events to keep those states reproducible. Measurements use
the same 850 ms process sampler and one-to-seven-second window per checkpoint.

| State | Control working set (MiB) | Control private (MiB) | Final working set (MiB) | Final private (MiB) |
| --- | ---: | ---: | ---: | ---: |
| Before the first surface | 16.07 | 5.20 | 16.04 | 5.24 |
| Idle, collapsed | 105.05 | 124.79 | 104.80 | 123.97 |
| Notch expanded | 116.13 | 132.55 | 115.88 | 131.78 |
| App window open, notch collapsed | 116.51 | 134.22 | 117.32 | 134.28 |
| Long reply complete, both windows open | 146.93 | 172.47 | 148.91 | 173.56 |
| App window closed, notch collapsed | 131.14 | 154.24 | 133.50 | 156.20 |
| After reopening, replying and closing again | 139.38 | 162.62 | 143.24 | 165.84 |
| After another expand/collapse | 140.37 | 166.15 | 144.88 | 169.10 |
| After the next expand/collapse | 140.41 | 163.96 | 145.12 | 168.67 |

Each cell is the median of seven samples. Both measured runs exited with code 0.
At the final collapse, the two turns retained 146,988 bytes of string capacity in
the control and 110,800 bytes in the final build, equal to their combined byte
length. Live Rust allocations fell from 3.469 to 3.439 MiB at that checkpoint.
Process working set and private bytes both increased by 4.71 MiB in this pair.
The observed saving is limited to the reply buffers. The aggregate retained
process growth remains unresolved.

Both scratch builds counted live requested bytes through Rust's system allocator.
The meter excludes native allocations such as SQLite and the graphics driver.
SQLite supplied its own live and high-water counters. A temporary Iced wgpu
probe polled the device and reported allocator totals at the labeled checkpoints.
In the control, the probe continued past the nine states to test process-heap trimming,
shared atlas reset, and replacing the notch renderer while keeping the device and surface.

Two additional diagnostic runs compared drawing the full transcript with retaining
the same transcript while skipping its view. Drawing the first long reply took
20.98 MiB of live Rust allocations at the settled checkpoint. Closing the view
brought that to 2.43 MiB. The run that skipped the view was already at 1.98 MiB
before close. After the second reply and two further cycles, dropping the cached
replies freed 1.87 MiB live in the drawing run and 0.95 MiB without the view.
The difference includes Iced's styled spans. Cached replies stay available to
reopen the transcript without reparsing it.

Shrinking the two finished turns released 36,188 bytes of spare string capacity.
The empty instructions editor accounted for 24 live Rust bytes in its reset probe.
Replacing the font system after closing the compositor released 56–98 KiB of live
Rust allocations. That probe covers the font system's state after the renderer and
paragraph trees are gone. SQLite reported zero live bytes at every settled checkpoint,
with a 486,536-byte peak during the two-reply workload.

The Windows sandbox affected both exploratory runs. A hot thread whose start
address mapped to `NvMessageBus.dll` took sustained CPU from the first DX12 surface.
Working set grew even with the transcript view suppressed. The paired process
measurements use the normal Windows logon session, which removed that busy loop.

The shared glyph textures totaled 384 KiB in the wgpu report at every checkpoint.
Resetting the atlas gave the same totals. DX12 allocator reservations rose from
20 MiB on the cold sliver to 32 MiB at the first reply and stayed there after
both app closes. Replacing the remaining notch renderer after the final cycle
released 5.75 MiB of live GPU suballocations and 4 MiB of reserved blocks while
the device stayed alive. Manual heap reclamation dropped the control's process
private bytes from 163.96 to 162.57 MiB. Process-private memory stayed near
163 MiB through the atlas and renderer resets. Iced releases the app window's
renderer at close. The notch keeps its own renderer, and Iced 0.14's window API
has no operation to recycle it independently of the window.

The exploratory build with an extra heap-reclaim hook after collapse measured
164.19 MiB private at the final cycle, against the control's 163.96 MiB. The
final change is limited to releasing spare reply-buffer capacity.

`cargo fmt --check`, `cargo clippy --offline --all-targets -- -D warnings`, and
`cargo test --offline` passed with 375 tests and five existing ignores. The new
regression failed on the control and checks that success, failure and cancellation
preserve reply text and release spare capacity.

## Auto-hide notch (2026-11-06)

Checked on Windows 11 (100 % scale) with a debug build and a scratch `BLOOP_DATA_DIR`,
using `WindowFromPoint` to see which process owns each screen point:

| Check | Result |
| --- | --- |
| At rest only the sliver belongs to bloop; points 70 px right of it and 20 px below it belong to the window underneath | Pass |
| Resting the cursor on the sliver for 0.7 s shows the pill with the mascot | Pass |
| Moving away shrinks back to the sliver within 1.2 s | Pass |
| Clicking the pill opens the full panel | Pass |
| Activating another window closes the panel | Pass |
| Settings › Peek test (debug only) shows "Hi! This is a peek." and returns to the sliver by 5 s | Pass |
| A borderless fullscreen top-most window hides the sliver within the 2 s poll; it returns after the window closes | Pass |

Not checked: a real fullscreen game or video, the lock screen, mixed-DPI monitors,
and a reply finishing while the panel is closed (covered by unit tests only).

## Unsloth Studio, Claude Code and Codex providers (2026-11-07)

Automated: `cargo test` — 35 library, 44 app, 7 CLI-process and 10 HTTP-transport tests
pass (plus 3 opt-in real-CLI checks: `cargo test --test cli -- --ignored`, all passing); `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` are clean.
The CLI-process tests run a fake CLI (`examples/fake_cli.rs`) and prove the prompt
arrives on stdin, replies stream, the idle deadline fires, a signed-out CLI gets a hint,
and cancelling kills the CLI and its child, directly and through a `.cmd` shim.
After the final review: a refused tool event kills the CLI at once, Codex items are
allowlisted, re-running setup keeps a working configuration, and turn markers carry a
random per-request nonce.

Checked by hand on Windows 11 with a debug build and a scratch `BLOOP_DATA_DIR`
(Claude Code 2.1.316, Codex 0.159.3; Ollama and Unsloth Studio not running):

| Check | Result |
| --- | --- |
| Setup's model step lists Claude Code and Codex and preselects one | Pass |
| Claude Code replies from the notch ("pong") with the user's own sign-in | Pass |
| Codex replies from the notch ("pong"); badge reads "Codex" | Pass |
| No bloop-started `claude`/`codex` process remains after a reply | Pass |
| Force-quitting bloop mid-reply kills `cmd` → `node` → `codex.exe` | Pass |
| Cancelling a real Codex reply kills its process tree (`cargo test --test cli -- --ignored`) | Pass |
| Codex starts no MCP servers with bloop's flags (user has Firecrawl, Neon, Supabase configured) | Pass |

Not checked: Unsloth Studio against a running server (transport tests cover its
OpenAI-compatible stream, bearer key and 401 message), saving a key from the Settings UI
on a real Unsloth, and Escape cancelling a reply while the prompt has focus (it doesn't;
that predates this work — the Stop button cancels).

## Installer (2026-11-07)

`installer\build.ps1` builds `dist\bloop-setup-0.2.0.exe` (6.5 MB, Inno Setup 6.7.3).
Checked on Windows 11 by upgrading an existing 0.1.0 install that had chats in it, with
`/VERYSILENT /TASKS=""`:

| Check | Result |
| --- | --- |
| Setup exits 0 with no admin prompt; files land in `%LOCALAPPDATA%\Programs\bloop` | Pass |
| `bloop.exe` replaced and shows the mascot icon | Pass |
| Uninstall entry "bloop 0.2.0" written (it was missing from the 0.1.0 install) | Pass |
| Start Menu shortcut present; no Run value when the task is not selected | Pass |
| Chats and settings (`%LOCALAPPDATA%\bloop\bloop.sqlite3`) untouched by the upgrade | Pass |
| The single-instance mutex (`Local\bloop-app`) refuses a second copy | Pass (dev build) |

Not checked: uninstalling (it would remove the user's real install), the "Also delete your
bloop chats and settings?" prompt, the wizard UI pages, start-with-Windows after signing
out and in, and SmartScreen on another PC. Bitdefender quarantined the first build and the
build scripts; add the project and `%USERPROFILE%\.rustup` / `.cargo` as exceptions.

## Smooth motion, icons and customization hub (2026-11-07)

Automated: `cargo test` — 46 library, 58 app, 7 CLI-process and 10 HTTP-transport tests pass;
`cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` are clean. Springs are
tested for settling time per preset at 60 and 144 Hz, no overshoot, momentum on reversal,
and clamped stalls; the app tests cover reversal mid-animation, reduce motion, no frames at
rest, notch placement, hub navigation, live appearance changes, hover delay and old configs.

Checked by hand on Windows 11 with a debug build, a scratch `BLOOP_DATA_DIR` and
`BLOOP_FRAME_LOG`, on a 360 Hz monitor (RTX 4070 Ti SUPER):

| Check | Result |
| --- | --- |
| Frames follow the display: median interval 2.76 ms (360 Hz) | Pass |
| 9 of 10 animations had no frame over 2.5 × the median (longest 4–5.6 ms); the first open, which also builds setup, had 10 frames up to 11.2 ms | Pass |
| Clicks beside the sliver, beside the pill, beside and below the open panel reach the window underneath; inside the notch they reach bloop | Pass |
| Header shows sun/moon, sliders and chevron icons; "Customize" tooltip on hover | Pass |
| Hub grid shows four tiles with icons and summaries | Pass |
| Look: Teal and Light apply instantly (moon icon, teal toggle) | Pass |
| Notch: L widens the panel to 600 px and Right moves it to the right edge (24 px inset), live | Pass |

Not checked: Reduce motion following the Windows "Animation effects" toggle (changing it is a
system setting), Follow Windows across a real theme switch, 60 Hz monitors, mixed-DPI or
multi-monitor setups, and moving the notch between monitors while running.

## Auto-update (2026-11-07)

Automated: `cargo test` — 52 library, 72 app, 7 CLI-process, 10 HTTP-transport and 9 update
tests pass (plus opt-in network checks: `cargo test --test update -- --ignored`); clippy
`-D warnings` and `fmt --check` are clean. Update tests run a local fake GitHub: newer/none,
rate limit and HTML replies, no releases yet (404), checksum mismatch, size overrun, refused
off-GitHub redirects, and leftover `.part` files.

A throwaway probe installer showed that a silent setup started while the app's mutex is held
exits with code 1 (nothing installed), and that `InitializeSetup` runs before Inno's AppMutex
check, so bloop's installer now waits there (up to 15 s) during self-updates.

End to end on Windows 11 with real releases on `LaurentMaxhuni/bloop`:

| Check | Result |
| --- | --- |
| `installer\release.ps1` builds, writes the `.sha256` and publishes v0.3.0 and v0.3.1 | Pass |
| The public API lists both assets; the checksum file matches the updater's format | Pass |
| Silent upgrade 0.2.0 → 0.3.0 with `/RELAUNCH=1` installs and reopens bloop | Pass |
| A running 0.3.0 finds v0.3.1 33 s after start, downloads 6.9 MB and verifies it | Pass |
| It peeks "Update 0.3.1 ready — click to restart"; one click updates and 0.3.1 is running 3 s later | Pass |
| Chats (8 turns), provider, setup state, shortcuts and start-with-Windows choice kept across both updates | Pass |

Not checked: the 6-hour repeat, "Check now" and the auto-update switch by hand (unit tests
only), a download interrupted by quitting, an installer blocked by antivirus at launch, and
renaming the repository. The ready message wraps to two lines in the pill.

## App window (2026-11-09)

Automated, run on the `feat/app-window` branch: `cargo fmt --check` clean; `cargo clippy
--all-targets -- -D warnings` clean; `cargo test` passes with 58 library, 89 app, 7 CLI-process
(3 ignored), 10 HTTP-transport and 9 update (1 ignored) tests; `cargo build --release` succeeds
(one dead-code warning, `Message::PeekTest` never constructed, present in the release build only).

Verified by reading `installer/bloop.iss` and `src/platform.rs`/`src/launch.rs` (installer not
built, build.ps1 not run):

| Check | Result |
| --- | --- |
| Installer autostart Run value is `"{app}\bloop.exe" --background` | Pass (source) |
| Installer `/RELAUNCH=1` entry runs `bloop.exe --background` | Pass (source) |
| In-app autostart value is `"<exe>" --background`; `--background` parses to the notch-only launch | Pass (unit tests) |

Pending human check: a copy of bloop installed on this machine was running and holding the
single-instance lock, so the new build was not launched.

| Check | Result |
| --- | --- |
| Fresh `BLOOP_DATA_DIR` shows onboarding in the app window, no notch; finishing opens notch and Home | Pending human check |
| Closing the window mid-setup opens the notch; setup returns next launch | Pending human check |
| Manual launch after setup shows notch and Home | Pending human check |
| `--background` shows the notch only | Pending human check |
| Second launch with the window closed, open, and minimized shows and focuses it | Pending human check |
| Tray Settings and the notch settings icon open the window | Pending human check |
| Closing the window leaves bloop running; tray Quit exits | Pending human check |
| Installer built with `installer\build.ps1` writes the Run value with `--background` | Pending human check |
| Self-update relaunch starts bloop with `--background` end to end | Pending human check |

## Codex streaming, rich replies (2026-11-11)

Automated: `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` are clean;
`cargo test` passes 69 library, 97 app, 8 CLI-process (3 opt-in ignored), 10 HTTP-transport and
9 update tests. New tests cover the Codex app-server handshake (MCP servers disabled by name,
default model from `model/list`, one `turn/start`), commentary filtering, refused server
requests, failed-turn messages, TeX parsing and Unicode conversion, `$5 and $10` and code staying
literal, incremental Markdown parsing while streaming, and a prompt reaching the CLI on a runtime
capped like the app's. That last test failed with the old cap of 2 blocking threads ("The CLI
stopped responding") and passes with 4.

Real CLIs (`cargo test --test cli -- --ignored`, Claude Code 2.1.310, Codex 0.153.4): all three
pass. Codex replies now arrive in many pieces; a direct app-server probe showed the first delta
about 4.5 s after start, where `codex exec --json` delivered the whole reply at about 13 s.

Checked by hand on Windows 11 with a debug build and a scratch `BLOOP_DATA_DIR`:

| Check | Result |
| --- | --- |
| Seeded reply: heading, bold, inline code, list, link, inline math as Unicode | Pass |
| Display math: integral with limits, sum with limits above/below, stacked fraction, 2×2 matrix | Pass |
| Rust code block: language label, Copy button, syntax colours | Pass |
| "It costs $5 and $10" stays plain text | Pass |
| Live Claude Code reply streams into the notch with display math and a Python block mid-stream | Pass (after the blocking-thread fix; before it, Claude reported no input on stdin) |

Not checked: a Codex reply inside the running app (the attempt was abandoned when simulated
keystrokes left the notch), clicking Copy and links, the light theme, non-Windows fonts.
Release executable: 18.1 MiB (15.2 MiB for the installed 0.3.1), mostly syntect's syntaxes.

Landing page: both JSON-LD blocks parse, the 9 FAQ answers match their `FAQPage` entries, the
description is 144 characters, and the page has no horizontal scroll at 375 px.

## Sign in with ChatGPT (2026-11-11, written by Codex, reviewed here)

Automated: on the combined tree, `cargo fmt --check` and `cargo clippy --all-targets -- -D
warnings` are clean and `cargo test` passes (75 library tests, including callback parsing with
state and client checks, a loopback listener that ignores unrelated requests, ID-token
issuer/audience/nonce/expiry binding, and a DPAPI round trip of a 5000-byte session).

Reviewed: PKCE (S256), random state and nonce, a loopback-only callback that checks the Host
header and rejects duplicate parameters, RS256 ID-token signature checks against the issuer's
JWKS, revocation only on the issuer's origin, no redirects or proxies, bounded response bodies,
DPAPI-encrypted session storage, and Responses requests with `store: false`.

Not checked: a real sign-in, token refresh or ChatGPT reply. Those need a person to approve the
sign-in in a browser with an eligible ChatGPT plan.

## Paced reveal and reply moods (2026-11-12)

Measured: a one-off probe with the real Codex CLI (`cli::chat` on a runtime capped at
`BLOCKING_THREADS`) logged a timestamp for each delta. The first token came at 5.1 s and the
last at 6.5 s, often several per read, which confirmed that streaming worked but was too
quick to see. The probe was removed afterwards.

Automated: `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` are clean, and
`cargo test` passes. New UI state tests: a burst types out over several ticks and Bloop laughs
only after it has caught up (joke prompt), reduced motion shows text at once, a failed reply
keeps its partial text and makes Bloop mad, a stopped reply stays mad while older replies
sleep, everything sleeps after the nap delay, and the laugh check ignores "punctuation" and
"lollipop".

On screen: a dev build on scratch data (`BLOOP_DATA_DIR`) with a seeded chat drew the sleeping
Bloop on an older reply and the laughing Bloop ("is cracking up") on a joke reply. Both read
clearly at 22 px.

Not checked on screen: the live run (thinking, then typing, then happy) and the Mad face. The
run to see them ended early: the chat panel had closed before a scripted click, so the click
landed on another window. Unit tests cover these states, but no one has looked at them yet.

## Monitor placement (2026-11-12)

Automated geometry covers left/centre/right, negative desktop coordinates, a nonzero
work-area top, and 100%, 125%, 150%, and 200% scaling. Reviewed the pinned winit 0.30.13
WM_DPICHANGED handler: its suggested-rectangle SetWindowPos completes inside the handler.
The placement callback reapplies the intended physical rectangle after the first move.
Required gates: cargo fmt, cargo clippy --all-targets -- -D warnings, cargo test.
No bloop executable was launched. Actual monitor selection, focus ordering and cross-DPI
movement remain unverified on screen; test both directions between differently scaled
monitors, with the foreground window on each monitor and with a bloop window foreground.
All three gates passed. cargo test required the normal Windows session: the sandbox could not access Credential Manager for two existing secrets tests. Real-CLI and live-GitHub tests remain ignored.

## Independent clipboard shortcut (2026-11-12)

Unit coverage checks distinct Toggle/Ask routing, disabling Ask without affecting Toggle,
invalid syntax, duplicate bindings in either direction, idempotent registration and
preserving the old binding after registration failure. Both shortcuts reuse validate_shortcut.
No desktop hotkeys were registered in these tests; Windows registration and actual key
presses remain unverified. UI integration is intentionally just an empty Event::Ask arm.
Passed: cargo fmt, cargo clippy --all-targets -- -D warnings, and cargo test (normal Windows session; existing live tests ignored).

## Connection diagnostics (2026-11-12)

Loopback tests cover Ollama/OpenAI/Unsloth model-list success, missing and empty models,
401/403, 404, refused port, a silent server timeout, a TLS certificate alert, malformed
JSON, and invalid URLs. Requests are body-free GETs to api/tags or v1/models, with no chat.
Model suggestions stop at five. Unit checks cover CLI path/missing reports and ChatGPT's
signed-out/plan-disabled gates. Live ChatGPT authentication/model access and real CLI
sign-in were not exercised. CLI hints follow the vendors' installation documentation:
https://support.claude.com/en/articles/14554922-claude-code-user-faq
https://github.com/openai/codex/blob/main/README.md
Passed: cargo fmt, cargo clippy --all-targets -- -D warnings, and cargo test (normal Windows session). All eight loopback diagnostics passed; the silent-server check returned in about three seconds.

## Markdown export helpers (2026-11-12)

Unit tests cover transcript order, preserved Markdown/Unicode, interrupted and empty replies,
empty titles, invalid filename characters, case-insensitive device names (including those
with extensions and superscript digits), extension normalization and UTF-16 length bounds.
The Windows Save-dialog API compiles with its added windows crate feature. Its buffers,
cancellation/error branch and worker-thread ownership were reviewed against Microsoft's
API documentation. The dialog was not opened; save/cancel/overwrite interactions and
non-Windows compilation remain unverified. No bloop executable was launched.
Passed: cargo fmt, cargo clippy --all-targets -- -D warnings, and cargo test (normal Windows session): 220 passed, four existing live-network/CLI tests ignored.

## v1.1–v1.3: reply actions, profiles, clipboard ask, chats (2026-11-12)

Passed on the branch `feat/v1.1-v1.3`: `cargo fmt --check`,
`cargo clippy --all-targets -- -D warnings`, `cargo test` (245 passed, 4 live CLI tests
ignored as usual).

Covered by tests: Retry and Edit & resend replace the last turn and are ignored while
streaming; New chat keeps the old chat listed; switching profile in a chat with history
starts a new chat; a chat's local history isn't sent after the default changes to a cloud
endpoint (Send and Retry); a deleted profile blocks sending; chats imported from the old
single history are never sent; clipboard text is fenced, capped, sent once, refused when
the whole prompt is too long and dropped on chat change or a late read; keys are stored
per endpoint origin and a typed key is dropped when the server or profile changes; the
storage queue keeps the outgoing chat's save ahead of a chat load, a delete removes that
chat's queued saves and runs after the save in flight, and Quit waits for queued jobs;
storage migration, listing, search, rename and delete against real SQLite files; relative
dates. Codex reviewed the branch and found seven problems (all fixed, with tests above); a
second Codex review of the fixes stopped at its usage limit before reporting.

Not verified: none of the new UI was looked at or clicked in a running bloop, because the
installed copy was running and a dev build would only signal it. Not exercised: the Save
dialog, the second global hotkey on the desktop, Test connection against real servers,
moving across monitors with different scaling, and the migration on a real 0.4 database.

## Icon buttons and default profile (2026-11-12)

Passed: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`
(249 passed, 4 ignored as usual), built in a separate target directory because a running
debug bloop held `target/debug`.

Covered by tests: every `Icon` has a glyph in the subset font (and a left-out one
doesn't); the star makes a profile the default, New chat starts on it, Save leaves it
alone, deleting it returns the star to Main, and a missing id can't be starred; a profile
is deleted only after Delete is confirmed, Keep cancels; deleting another profile leaves
the one being edited open; `default_profile` round-trips and a dangling one loads as 0.

Not verified: the new icons, tooltips and profile rows weren't looked at in a running
bloop, because a debug copy was running and a second one would only signal it.

## Deleting the chat's profile, default picker (2026-11-14)

Bug: deleting the profile the notch's chat used left the chat on a missing profile. With
no saved profiles left the menu disappeared, New chat only showed once the chat had turns,
and every prompt answered "profile was deleted". Now an empty chat moves to the default
profile on delete (and on load), New chat shows whenever the chat's profile is gone, and
the Model page has a "New chats start on" menu plus a Default tag beside the starred row.

Passed: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test`.
`deleting_the_chats_profile_never_strands_the_notch` covers both the empty chat and the
chat with turns.

Not verified: the new menu and tag weren't looked at in a running bloop.

## Self-update end to end (2026-11-12)

Automated: `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` are clean.
`cargo test` passes: 93 library, 125 app, 8 CLI-process (3 ignored), 8 diagnose,
10 HTTP-transport and 9 update tests (2 ignored). New tests cover the retry schedule (5 → 10 → 20 min,
reset on success, never more than 6 h), migration leaving another copy's Run value alone, and
the installer's arguments and log path.

Real GitHub (`cargo test --test update -- --ignored`): `releases/latest` reports v0.4.0 with
`bloop-setup-0.4.0.exe` (8,332,809 bytes) and `bloop-setup-0.4.0.exe.sha256` (88 bytes). The
tag `v0.4.0` parses, and the asset names match `installer_name`. A build that thinks it is
0.0.1 finds 0.4.0, downloads it through GitHub's redirect to `release-assets.githubusercontent.com`,
verifies the SHA-256, and `ready()` accepts it.

Dry run (`cargo run --example update_dry_run`, Inno Setup 6.4, Windows 11 26300): fixture
installers 0.0.1 and 9.9.9 built from `installer/bloop.iss /DFixture`. Result:

| Check | Result |
| --- | --- |
| 0.0.1 installs silently with autostart and the desktop icon off | Pass |
| Old copy holds the fixture mutex; the update check against a local fake GitHub finds 9.9.9 | Pass |
| `download_from` streams 4.6 MB, checks size and SHA-256; `ready()` accepts it | Pass |
| Setup started with `update::installer_command` (the app's exact arguments) while the mutex is held | Pass |
| Setup waits: the old copy quits after 3.6 s, setup exits 0 at 4.9 s, and the relaunch comes 1.6 s after the mutex is released | Pass |
| Installed version becomes 9.9.9; the app is relaunched with `--background` | Pass |
| `install.log` is written next to the installer and records success | Pass |
| Unmodified (non-fixture) script still compiles with ISCC | Pass |
| Afterwards no fixture folder, uninstall entry, Start-menu shortcut or Run value is left | Pass |

On this machine, the HKCU Run value was `"C:\github-repos\bloop\target\debug\bloop.exe"
--background`, written by a dev build. That is the cause recorded in `docs/architecture.md`.
The installed copy is 0.4.0, the latest release, and `%LOCALAPPDATA%\bloop\updates` never
existed, so the installed copy never downloaded an update.

Not checked: the fixed app itself updating on the real desktop. A dev bloop was running and
holding the real mutex, and no release newer than 0.4.0 exists. Also not checked: the
`DeinitializeSetup` reopen after a failed install (no forced mid-install failure was staged),
the `CREATE_BREAKAWAY_FROM_JOB` path inside a kill-on-close job, the 6-hour repeat in real
time, and a check after sleep or hibernation.

## Chat queue fixes (2026-11-12)

Export of a chat that isn't open now queues behind any save of it, so the file has its newest
turns. Opening a chat ignores a late read once a reply, new chat, another open or a delete
came in between. Deleting a chat drops queued renames, reads and exports of it but keeps the
settings part of queued saves. A pasted API key is cleared when another server is picked or
a new profile starts. An update waiting on a save also waits for a reply in progress, then
installs after the save that follows it (`a_deferred_update_survives_a_reply`; its check was
corrected to look for the save in flight rather than in the queue). `cargo fmt --check`,
clippy and `cargo test` pass (93 library, 132 app, 8 CLI, 8 diagnose, 10 transport, 9 update).
Not checked in a running bloop.

## Prompt recall with Up and Down (2026-11-12)

`cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test --bin bloop`
(123 passed) are clean. `up_and_down_recall_this_chats_prompts` checks that Up on an empty
prompt brings back the newest prompt and then older ones, stops at the oldest, Down walks back
and clears, and Up does nothing on a typed draft. Recall is off while a reply streams, while
editing, and with clipboard text attached; it only reacts to unmodified arrows the prompt
didn't handle.

Not verified: pressing the keys in a running bloop (another copy held the single-instance
mutex), and the caret landing at the end of the recalled text.

Ctrl+N in the notch starts a new chat (124 tests pass). `ctrl_n_starts_a_new_chat_only_in_the_open_notch`
checks it does nothing while the notch is closed or for another window. Not pressed in a
running bloop.

## Custom instructions (2026-11-12)

Passed: `cargo fmt`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
and `cargo test` (260 passed, four existing live CLI/network tests ignored). The suite
was rerun after boxing save-job config snapshots. The initial sandbox run could not
access Credential Manager; the complete suite passed with normal Windows access.

Covered: old config defaults, trimmed multiline round-trip, UTF-8 byte limits,
unchanged empty system text, appended instructions and exact context-budget boundary;
Ollama/OpenAI HTTP payloads via loopback fixtures, ChatGPT developer payload and CLI
flattening; editor loading, edits, Save/clear, oversized draft rejection, shared
instructions across profiles and draft reset on reopening.

Not checked: appearance or interaction in a running app, or instruction-following by
live models. No bloop app was launched; the installed copy was left running.

## Notch context, icon buttons and dropdowns (2026-11-12)

Passed: `cargo fmt`, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
and `cargo test` (266 passed, four existing live CLI/network tests ignored). Builds used
the worktree's default `target/debug`; `CARGO_TARGET_DIR` was not set. The initial sandbox
run failed `secrets::tests::blank_key_removes` and `secrets::tests::credential_round_trip`
because Credential Manager had no logon session; both passed with normal Windows access.

Covered: all three context modes select the newest complete pairs in chronological
order (12, 3, or none), skip interrupted turns, keep the system message/instructions and
current prompt, and respect the 32 KiB budget. Old config defaults and all mode round-trips
pass. UI state tests check immediate application and queued saves without saving pending
Model edits, and key paste trimming, empty clipboard, provider/endpoint/profile mismatches
and environment-key handling. The existing subset-font test verifies all reused icons.

Reviewed Iced widget 0.14.2 source: pick-list padding flows to the overlay menu, while
menu style has no item-padding field. Reviewed all NotchWidth panel sizes: S is 480 px
(424 px inside panel padding), M 540 px and L 600 px. The model control is bounded and
clipped to 156 px; wrapping the footer keeps its controls within the available width,
including word fallbacks. Settings/setup dropdowns share the larger item padding.

UI not viewed in a running app. No bloop executable was launched. Actual clipboard
access, tooltip placement, copied-state appearance and dropdown/footer rendering at
different Windows scales remain unverified. The mascot implementation and Appearance
mascot toggle were left untouched. No dependencies or font glyphs were added.

## Mascot outfits (2026-11-12)

`cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass (101 library,
128 app, and the CLI, diagnose, transport and update suites). New tests: a `Look`
round-trips, old configs load the default and a partial one fills in the rest; **Surprise
me** never repeats the current outfit (500 seeds); picking a look applies and saves at once;
clicking Bloop makes it laugh.

Checked by eye only in an SVG mock that copies the drawing's coordinates (idle face, all hats
but party and wizard, all eyewear, all outfits): everything sits on the body and inside the
canvas. Not checked: the real Iced drawing in a running bloop (another copy held the
single-instance mutex), the party and wizard hats, other moods with accessories (a hop with a
tall hat, sleepy z and mad mark beside a hat), and the Appearance page's layout at 900 px.


## 0.5.0 release build (2026-11-12)

`cargo build --release` and the full checks pass on the merged branch (104 library, 140 app,
8 CLI, 8 diagnose, 11 transport, 9 update). The release exe was started against a scratch
`BLOOP_DATA_DIR` with outfits seeded into its settings, and screenshots were taken:

| Check | Result |
| --- | --- |
| Setup screen's 96 px Bloop in wizard hat, round glasses, robe, lilac coat | Pass: hat sits on the head inside the canvas, glasses frame the eyes, robe follows the body |
| Party hat, shades, bow tie, mint coat | Pass |
| Top hat, monocle, cape, classic coat | Pass: cape hangs behind the body |
| App window Home page reports bloop 0.5.0 | Pass |

Not checked: the Appearance page's Bloop section, the Model page (custom instructions, Paste
key, bigger dropdowns) and the open notch (context selector, header and greeting Bloop,
prompt recall, Ctrl+N). Synthetic mouse clicks and hover didn't reach the window, and
AGENTS.md says not to drive the desktop, so these need a person.

## Profile ids are never reused (2026-11-12)

Review finding on PR #7: deleting the highest-numbered profile let the next new profile take
its id, so chats that kept the old id would quietly continue on the new profile's model.
`Config.last_profile_id` now records the highest id ever handed out (raised on create and on
delete, and never below a saved profile's id on load), and `next_profile_id` counts from it.
`a_deleted_profiles_id_is_never_reused` covers delete → create → reload. Full checks pass
(104 library, 141 app, integration suites). Limitation: a config saved by 0.5.0 or older
after deleting its top profile has no record of that id; the first delete with this build
starts recording.

## Linux port (2026-11-13)

Automated: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test`
pass on Windows (local) and on Ubuntu 22.04 (CI job `linux`), and the same job builds the
AppImage. Pure Linux logic (backend choice, shape rectangles, scale factor, monitor choice and
work areas, shortcut triggers, tiling detection, desktop-file quoting, theme values, file URIs,
update decisions, keyring vault) is also tested on Windows.

Manual checks per desktop. Values: pass, fail, not possible on this desktop, or not yet checked.
None of these have been run on real desktops yet.

| Check | GNOME Wayland | KDE Plasma Wayland | Hyprland or Sway | Xfce (X11) |
|---|---|---|---|---|
| Notch at Centre / Left / Right | not yet checked | not yet checked | not yet checked | not yet checked |
| Stays on top of normal windows | not yet checked | not yet checked | not yet checked | not yet checked |
| Shape and click-through outside it | not yet checked | not yet checked | not yet checked | not yet checked |
| Not in taskbar / Alt-Tab | not yet checked | not yet checked | not yet checked | not yet checked |
| Hides for a fullscreen X11 app | not yet checked | not yet checked | not yet checked | not yet checked |
| Hidden by a fullscreen Wayland app | not yet checked | not yet checked | not yet checked | not possible on this desktop |
| Tray icon and menu | not yet checked | not yet checked | not yet checked | not yet checked |
| Toggle shortcut | not yet checked | not yet checked | not yet checked | not yet checked |
| Ask-about-clipboard shortcut | not yet checked | not yet checked | not yet checked | not yet checked |
| Prompt has focus after the shortcut | not yet checked | not yet checked | not yet checked | not yet checked |
| Second launch, `--toggle`, `--ask` | not yet checked | not yet checked | not yet checked | not yet checked |
| Start on login | not yet checked | not yet checked | not yet checked | not yet checked |
| API key and ChatGPT sign-in in the keyring | not yet checked | not yet checked | not yet checked | not yet checked |
| Light/dark follows the system | not yet checked | not yet checked | not yet checked | not yet checked |
| Export chat (Save dialog) | not yet checked | not yet checked | not yet checked | not yet checked |
| Links open in the browser | not yet checked | not yet checked | not yet checked | not yet checked |
| Self-update of the AppImage | not yet checked | not yet checked | not yet checked | not yet checked |
| Tiling rule card and rule work | not possible on this desktop | not possible on this desktop | not yet checked | not possible on this desktop |

### Virtual X11 run and review fixes (2026-11-13)

The real `bloop` binary ran in a cloud container: Xvfb (2560×1080, one RandR monitor), Openbox
and then i3, a private D-Bus session with GNOME Keyring, Mesa software rendering (llvmpipe), no
portal and no tray host. A scratch `BLOOP_DATA_DIR`, `HOME` and `XDG_RUNTIME_DIR` were used.
Windows were checked with `xwininfo`/`xprop` and screenshots; clicks went only to that virtual
display. This is not a real desktop: no GPU, compositor, Wayland, portal or tray.

Bugs this found, each fixed and checked again the same way:
- **Keyring prompts blocked startup.** Opening the app window read the key status on the UI
  thread, and every read unlocked (or created) the default keyring. On a keyring that was never
  set up, bloop showed no window until the system prompt was answered; each Cancel brought the
  next prompt (six before the window appeared). Status checks now only search item attributes
  (no unlock, nothing created); reading a secret unlocks only an existing, locked item; saving
  still opens and creates the keyring. After the fix the setup window appeared at once with no
  prompt. Covered by `status_checks_never_read_the_secret`.
- **The notch never appeared.** It isn't resizable, so winit pins min = max = its 120×5 starting
  size in `WM_NORMAL_HINTS`, and Openbox refused the resize to the 600×580 canvas. The window
  sat at the centred x for 600 px with 120 px of width, so the outline fell outside it.
  Placement now sets the size hints to the new size first; afterwards the window was 600×580 at
  x = 980 with its shape (117×5) centred.
- **wgpu panic opening the app window after the notch:** `Requested alpha mode PreMultiplied is
  not in the list of supported alpha modes: [Opaque, Inherit]`. Iced picks one alpha mode from
  the first surface; the opaque app window gets a visual without alpha. Opened the other way
  round, the notch would have been drawn opaque. The app window is now transparent on Linux too
  (it paints its own opaque background); both orders opened without a panic.

Also checked: the notch's `_NET_WM_WINDOW_TYPE_UTILITY`, `SKIP_TASKBAR`, `SKIP_PAGER` and `ABOVE`;
`bloop --toggle` opening the running copy's notch over other windows and `--ask` reaching it,
with one process left; the socket and lock files in `$XDG_RUNTIME_DIR/bloop`; i3 floating the
notch at the top centre without a rule; `--background` showing only the notch; the tray and
portal being absent logged as such, without a crash.

Review fixes in the same change: a single-instance `flock` replaces the stale-socket takeover
(two copies starting together could both bind); a cleared Ask shortcut is ignored on the
portal (a portal session can't unbind one shortcut); the notch stays hidden if presence hid it
while it was prepared; a dev build no longer rewrites the launcher entry of another copy that
still exists; GNOME's animation switch is followed while running; `update-desktop-database` is
reaped; a release-page notice clears when nothing is newer.

Known and left as they are: `_NET_WORKAREA` covers the whole desktop, so a panel on one monitor
also offsets the notch on the others; the CLI's process group is killed with `killpg` on its
pid, which in principle could reach a reused group id once every process in it has exited.

`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` (321 passed,
2 ignored) pass on Linux; `cargo clippy --target x86_64-pc-windows-gnu --all-targets -- -D
warnings` passes, which checks the Windows code but not the MSVC build CI runs.

## Recording a shortcut (2026-11-14)

Shortcut & startup has a **Record** button beside each shortcut field. While it records, the
field becomes a box with a focus-ring border reading "Press keys…", then the modifiers held
("Ctrl+…"), then the combination ("Ctrl+Shift+K · Enter to save"); the hint under it changes
too. Enter, Esc or **Done** stops it. A combination that differs from the saved one is checked
with the same rules as Save (`validate_shortcuts`, shared with `settings_to_save`: it parses,
and the two shortcuts differ) and is then saved and registered at once; otherwise the error
shows where Save shows it and nothing is saved. Enter and Esc never become part of the
shortcut, even with a modifier held. A key without Ctrl, Alt or Super is refused, so a plain
letter or Shift+letter can't take over typing everywhere. Keys are named by their physical
position (`Code`, as `global_hotkey` registers them), so `Ctrl+Q` means the same key on any
layout. Leaving the page or closing the window drops an unfinished recording. The key listener
is subscribed only while recording, and only key presses in the app window count.

Seven state tests in `ui::tests::shortcut_recording` feed `RecordKey` events through `update`:
Enter saves and queues one settings save; Esc with Alt held saves `Alt+7`, not `Alt+Escape`;
re-recording the saved combination or stopping with nothing pressed saves nothing; keys without
Ctrl/Alt/Super are refused; the other shortcut's combination shows "The two shortcuts need to
be different." and leaves config and draft alone; a key in the notch window is ignored and
leaving the page cancels; and recorded names (`Super+F5`, `Alt+Space`, `Ctrl+Shift+Slash`, an
AZERTY A as `Ctrl+Q`) are what the parser accepts. `cargo fmt --check`, `cargo clippy
--all-targets -- -D warnings` and `cargo test` (336 passed, 5 ignored) pass on Windows.

Not checked: the page wasn't opened in a running build, because the installed copy was running
and a dev build would only signal it; key presses weren't simulated on the desktop. Not checked
on Linux. Known limits: a combination another program (or bloop itself) already holds as a
global hotkey is taken by Windows before the app window sees it, so it can't be recorded, and a
combination Windows refuses at registration still shows the existing "unavailable" warning
after saving. `Alt+Ctrl+B` and `Ctrl+Alt+B` aren't recognised as the same in the UI's
different-shortcuts check; the platform thread still refuses the duplicate.

## Tooltips wait before showing (2026-11-14)

Every tooltip (the icon buttons' `tip` and the code block's Copy) now shows after 700 ms of
hovering (`TOOLTIP_DELAY`) instead of at once, below its control with a 4 px gap. Iced 0.14's
`Tooltip::delay` schedules one redraw for when the time is up, so there's no polling while the
pointer rests. fmt, clippy and `cargo test` (336 passed, 5 ignored) pass. Not looked at in a
running build: the installed copy was running.

## Breaking bug audit and fixes (2026-11-20)

The numbered findings and baseline locations are in [the audit](bug-audit-2026-11-20.md).
Branch `fix-colead` covers findings 1–5, 7–14, and 18. The coordinator routed findings 6,
15, 16, and 17 to the rich-text, visual, and memory workers.

| Finding | Fix and regression evidence |
| --- | --- |
| 1. Failed save | The job retains the failed snapshot. `failed_save_survives_switching_and_a_successful_unrelated_save` proves that opening the chat recovers the latest reply, an unrelated save leaves the warning visible, and Quit schedules recovery. |
| 2. Failed delete | The chat remains active and writes stay queued until SQLite confirms deletion. `failed_delete_keeps_the_active_transcript` and `deleting_a_chat_waits_for_its_save_and_for_confirmation_from_storage` cover both outcomes and prevent a new reply while deletion is pending. |
| 3. Damaged turns | Startup keeps valid settings, opens the newest readable chat, and leaves damaged rows in place. `damaged_history_keeps_settings_and_other_chats_usable` uses a SQLite file with malformed legacy and current history. |
| 4. Legacy ID collision | The migration claims the old history and uses a SQLite-assigned ID in one transaction. `repeated_migration_of_the_same_snapshot_keeps_existing_chats` replays a stale migration with an occupied maximum row ID and preserves a rename made after migration. |
| 5. Unsavable settings | Settings and setup check the same serialization limit as storage. `oversized_settings_do_not_replace_the_live_config` verifies that a syntactically valid long endpoint leaves the live config intact. |
| 7. CLI containment | Windows job assignment errors stop the request before sending the prompt. Pipe worker handles are aborted on every exit. `job_adoption_rejects_a_reaped_process` and the existing cancellation and CMD-shim fixtures exercise Windows process lifecycle. |
| 8. CLI deadline | The absolute deadline also covers an async consumer waiting on stream output. `total_deadline_kills_cli_while_the_consumer_is_blocked` verifies the deadline error and termination of both fixture processes. |
| 9. Startup cache | A blocking worker validates regular cache files within the installer and checksum size limits. `cached_installer_must_fit_the_asset_limit_even_with_a_valid_checksum` rejects an otherwise valid oversized candidate. |
| 10. OAuth refresh | A refresh response preserves the saved refresh token until the server supplies a replacement. `refresh_preserves_the_existing_token_unless_the_server_rotates_it` covers both response shapes with fixture values. |
| 11. Export ordering | Coalescing preserves the save before an export and still collapses later redundant saves. `export_reads_the_save_queued_before_it` checks the exact queue order. |
| 12. Cancel hit region | Cancel returns the native window task when a busy peek collapses. `cancel_updates_the_hit_region_when_reduced_motion_collapses_the_peek` checks the state transition and the emitted task. |
| 13. Launch crash | Native OS arguments let launch parsing ignore malformed Unicode. `non_unicode_args_do_not_prevent_recognizing_flags` verifies recognition of a valid flag alongside malformed arguments. |
| 14. Stored integer overflow | Checked chat and profile IDs avoid wraparound, and relative timestamps use saturating subtraction. Tests cover a chat at `i64::MAX`, exhaustion at `u32::MAX`, and both timestamp extremes. |
| 18. Obsolete AppImages | Cleanup removes recognized older files for the current platform. `update_cleanup_removes_only_older_assets_for_the_current_platform` covers Linux asset names, checksums, and partial downloads with Windows fixtures. |

Windows passed `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`
(353 passed across seven suites, five ignored), and `cargo build`. The initial sandbox run
could not write the two test credentials because it lacked a Windows logon session. The
Credential Manager tests and full suite passed with access to that session.

Verification used local fixtures and state tests. Live provider sign-in and inference, the
real install/restart flow, physical desktop hit testing, and the Linux runtime were outside
these runs. The Windows process tests exercise descendants created by the fixture after
startup. Child creation and Win32 job assignment are still separate calls.


### Review follow-up (2026-11-20)

Windows CLI containment remains required before starting pipe workers or sending the prompt.
When Windows refuses job creation or assignment, the error preserves the native HRESULT and
suggests opening bloop directly if the launcher restricts child processes. The access-denied
fixture checks both the code and the hint. Existing process-tree tests cover the containment
and cancellation path.

Storage regressions cover an unsuccessful delete during Quit, a blocking worker panic after
switching chats, and a damaged-history notice that survives a successful save on the Chats
page. Before the fix, the Quit test left the notch closed and the history notice test populated
the write-failure warning.

Windows passed `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and
`cargo test` (357 passed, five ignored).

## Visual fixes: scroll follow, work-area fit, region, pill text, long words (2026-11-20)

Windows x64. Checked by reading the view code against Iced 0.14's layout rules and by
state tests; no scratch instance was launched (the user's installed bloop was running),
so none of these were screenshotted.

- Scroll follow (#15): chunks and typewriter ticks snapped the conversation to the end
  every time. `Follow` now only sticks while the reader is within 24 px of the end, and
  only a moved scroll offset decides (content growing under a still offset doesn't).
  Tests: `scrolling_up_stops_following_and_growth_alone_never_does`,
  `chunks_leave_a_reader_alone_until_the_next_prompt`.
- Panel taller than the work area: the 580 px panel ran under the taskbar on
  1366 x 768 at 125 % (574 px work area) and 1920 x 1080 at 200 % (516 px), hiding the
  prompt. Windows now cuts the window to the work area under its top and reports the
  logical height; the panel keeps an 8 px gap and a 260 px floor. Tests:
  `the_window_never_runs_past_the_work_area` (100/125/150/175/200 %, secondary monitors
  above and left of the primary, bad input), `panel_fits_short_work_areas`,
  `a_short_work_area_shrinks_the_open_panel_and_recuts_the_region`.
- Region a device pixel short: the frame before the spring snaps can round to the final
  logical size while a fraction short, and the settling frame skipped the recut. The
  settling frame now always recuts (once; idle frames still return early).
  `the_settling_frame_cuts_the_exact_final_region` fails without the fix.
- Pill text: a long status or peek ("Update 0.6.1 ready — click to restart") wrapped to
  a second line below the 40 px pill. It is now one line, cut with "…" by a character
  budget and clipped as a backstop; a peek's message takes the wordmark's place.
  Tests: `fit_line_cuts_on_characters_and_marks_the_cut` (CJK, emoji, combining marks),
  `pill_statuses_fit_on_one_line`.
- Long words: user messages, warnings, chat titles and search snippets, profile names,
  model ids, connection reports and paths used word wrapping, which can't break a URL or
  path, so they ran out of their bubble or card. `prose()` wraps inside such words. The
  Home summary rows' value column is now `Fill`, so long values wrap instead of pushing
  the chevron button out. Not unit-tested (Iced's `Text` keeps its wrapping private and
  the app has no headless renderer); needs a screenshot check.

Review follow-ups (same day): sub-pixel scroll steps now add up (`Follow` compares with
the last deciding offset; `subpixel_scroll_steps_add_up_to_a_move`); below 260 px the work
area caps panel, canvas and region together (`below_the_floor_window_canvas_and_region_agree`);
late answers from older placements and failed placements no longer change the cap
(`stale_or_failed_placements_keep_the_confirmed_height`).

Not verified: any of the above on screen, Linux (the cross `cargo check` stops at C build
scripts with no `x86_64-linux-gnu-gcc`; Linux returns no work height, so behaviour there
is unchanged), reply text wrapping in `ui/rich.rs` (another lane).

`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test`
(118 library, 191 UI, plus the integration suites) passed.

## Reply rendering bugs: math, Markdown, streaming (2026-11-20)

Fixed in `src/math.rs` and `src/ui/rich.rs` (lane: replies):

1. **Deeply nested TeX overflowed the UI thread's stack (breaking bug, routed by
   the coordinator).** Before the fix a 5000-deep input (`{` × 5000 or
   `\frac{` × 5000) made `parse`/`unicode` fail with `STATUS_STACK_OVERFLOW`
   (reproduced on the original code). The parser recurses per nesting level
   (`Parser::rows` → `atom_with_scripts` → `argument` → `group_body` → …); now
   `math.rs` caps nesting at `MAX_DEPTH = 64` (`Parser::enter`/`leave`), and past
   the cap `parse` returns `Node::Text(tex)` — the TeX is shown as written.
   `rich.rs` layout (`formula`) is bounded by the capped tree, so no separate
   guard was needed there (verified by the regression tests below, not by
   manual review of the render recursion).
2. **Streaming made plain prose quadratic in reply length.** `Reply::update`
   used to run `math::prepare(text)` plus `strip_prefix` per chunk (O(n) each),
   so a 300 KB reply streamed in 64-byte chunks took 17.7 s. `Reply` now keeps a
   `tail_clean` flag (the trailing line of the reply is free of `$`, `\` and
   backticks) and takes a fast path when the tail is clean and the delta is
   clean: the merged line converts to the old tail plus `convert_prose(delta)`,
   so the parse extends in O(delta) and the fast path checks lengths only
   (`text.get(self.source.len()..)` — O(1); the app passes the reply's text so
   far). Same 300 KB: 1.4 s (the residual is iced's `Content::push_str`, which
   re-parses the paragraph per update; out of lane).

Verification:

- Regression tests (all new):
  - `math::tests::deep_nesting_falls_back_to_text_on_a_small_stack` — 5000-deep
    `{` and `\frac{` inputs on a 512 KB-stack thread must return `Node::Text(tex)`
    and `unicode` must return the input as written (fails by aborting the test
    process before the fix).
  - `math::tests::nesting_below_the_cap_still_parses` — 30 levels still parse.
  - `math::tests::prepare_leaves_markdown_passthrough` — nested lists, tables,
    block quotes, headings, links with parentheses (`[a](b(c))`), inline code
    containing backticks, CRLF, emoji, RTL text, HTML-like text, a 5000-char
    line all pass through `prepare` unchanged.
  - `math::tests::prepare_leaves_code_and_prices_alone` — fenced code with no
    language, unknown language, unclosed while streaming; `$5 and $10`, `Just
    $5.` stay as written.
  - `math::tests::prepare_converts_inline_and_display_math` — `$b$` → `b`,
    `\[x^2\]` and `$$z^2$$` → ```` ```math ```` fences, `\(y\)` inline.
  - `math::tests::fuzz_prepare_parse_and_unicode_never_panic` — 3000 deterministic
    (xorshift) random strings over a TeX/Markdown alphabet plus every prefix of a
    400-deep pathological string: `prepare`, `parse`, `unicode`, `state` must not
    panic.
  - `ui::rich::tests::streaming_updates_match_a_full_prepare` — for seven texts
    (fences, math, CRLF, emoji, tables…), every cumulative prefix must satisfy
    `reply.prepared == math::prepare(&reply.source)` with no panic (the fast path
    is exercised on every update).
  - `ui::rich::tests::fuzz_streaming_never_panics_or_diverges` — 400 random
    cumulative texts: same invariant at every prefix.
  - `ui::rich::tests::fast_path_extends_clean_prose_and_gives_up_on_dirt` — the
    fast path returns the delta for clean appends and gives up when the tail or
    the delta contains `$`, `\` or a backtick.
- Commands run: `cargo fmt --check` (clean), `cargo clippy --all-targets -- -D
  warnings` (clean), `cargo test` — 124 passed (lib), 187 passed (bin bloop),
  plus the other crates' suites; nothing new ignored, nothing failing.
  `cargo test --test cli -- --ignored` not run (per AGENTS.md: spends quota, not
  needed for this lane).
- Not verified by running the app: a live render of a deep-nested reply or a
  long prose stream (no GUI run; the app can't be driven, and the installed copy
  may be running — per AGENTS.md I never close or signal it). State-level tests
  (`Reply::update`, `math::prepare`, `math::parse`) are the verification here.

### Review follow-up: streaming fast path on reused replies (2026-11-20)

A cross-review of the reply-rendering change found that `Reply::try_fast` took the new
text's tail by length alone. A reused `Reply` given longer text that doesn't extend the
old text (switching chats reuses replies by index in `sync_replies`) kept the old text
with the new tail appended. `try_fast` now requires `text.starts_with(source)` and falls
back to a full parse otherwise. `longer_unrelated_text_replaces_the_old_reply` fails
without the guard and passes with it. The reviewer's split-point check (every two-way
split of ten tricky inputs) matched a full parse everywhere; the one rendering
difference, indented code blocks streamed in chunks, also appears at baseline `1425657`.


## Coding-tool usage page (2026-11-29)

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass.
- `usage` unit tests: last `token_count` wins; null limits and a cut first line are skipped;
  newest session without limits falls back to an older one; missing folders are `None`; a passed
  reset reads as 0 %; Claude totals split by 5 h / 7 d, duplicate lines count once, non-assistant
  and malformed lines are ignored; RFC 3339 parsing checked against Python's `datetime`.
- `usage_page_reads_once_on_entry_and_renders_results`: opening the page starts one read, Refresh
  during a read is ignored, results and errors render.
- Real files on the dev machine (release build, throwaway example, removed): Codex's 5-hour and
  weekly windows read, each reset time inside its window's length; Claude Code totals non-zero
  for both spans. About 0.3 s per read.
- Claude de-duplication: in a real transcript, 23 of 41 replies were logged on several lines and
  every copy carried identical usage, so keeping the first copy is exact.
- Codex logs on that machine had two `limit_id`s: `codex` (the plan limit) and `premium` (always
  null windows). Only `codex` (or no id) is read.
- Not verified: the page on screen (the installed copy was running and only one bloop may run);
  Linux paths; Codex's file layout on other Codex versions.


## Companion (2026-11-29)

- `companion` unit tests: reminder phrases (at / in / tomorrow / tonight, 12- and 24-hour clocks,
  bare hours choosing the next of AM/PM), non-commands and questions stay chat, to-do / note / focus
  parsing, the due-time field, time formatting, civil dates and weekdays checked against Python,
  habit streaks, and a SQLite round trip (add, fire, snooze, plan, notes edit, habit toggle and
  cascade delete).
- UI state tests: quick commands don't start a model request and confirm in the status line; an
  ordinary question still sends; a due reminder peeks with its text; a stale reminder timer does
  nothing; focus starts (peek) and stops; Today, Tasks and Notes render.
- Not verified: the pages and peeks on screen; the reminder firing on wall-clock time after a real
  sleep/resume; Linux.


## Dictation (2026-11-29)

- Built whisper.cpp locally (MSVC 14.44, CMake from VS 2019 Build Tools with the NMake generator,
  libclang 18 for bindgen; the crate's pre-generated bindings are Linux-only and fail on Windows).
- `tests/dictation.rs` (opt-in, `--features dictation`): downloaded the tiny model through
  `dictation::download` with SHA-256 verification, then transcribed a 4 s Windows TTS clip in
  0.4 s (release): "Hello Blue. This is a dictation test for the notch." ("bloop" heard as "Blue").
- `microphone_records_16khz_mono` (opt-in): one second from the real default microphone gave
  15 809 samples, so the 16 kHz mono conversion works. The audio wasn't kept.
- Unit and UI tests: resampling and mixing, text cleanup, pinned models; hold and toggle flows,
  the other shortcut's release ignored, an early release honoured, the prompt target appends and
  opens the notch, typing failure falls back to the clipboard, shortcut validation, page renders,
  and a build without the feature says so; shortcut slots (dictation keys report release, no
  duplicates across slots); pinned presence peeks.
- clippy is clean with and without `--features dictation`.
- Not verified: typing into another app (that would mean driving the desktop with simulated keys,
  which AGENTS.md rules out); the full shortcut, mic, transcribe and type path on screen; CI's
  Windows image building whisper.cpp; Linux (not supported yet).

### Review follow-up (2026-11-29)

- Quick-command parsing sliced the original text at offsets from its lowercased copy, so
  characters whose lowercase has a different byte length (`İ`, the Kelvin sign) could panic on
  Send. Prefixes now match ASCII-case-insensitively on the original and words are lowercased one
  by one; `case_changing_characters_dont_panic` covers it (it panicked before the fix).
- Dictation steps (opening the microphone, transcribing, typing) run on their own threads instead
  of tokio's blocking pool, which is capped at `cli::BLOCKING_THREADS` (4) with 3 held by a CLI
  reply.
- Checked: `GGML_NATIVE=OFF`, `GGML_AVX512=OFF`, `GGML_AVX2=ON` in the release build's CMake cache.
  Dictation needs an AVX2 CPU. A peek doesn't take focus (only opening the notch calls
  `gain_focus`), so the "Listening…" pill doesn't steal the window dictation types into.
- Not checked: Linux clippy (cross-checking from Windows needs a Linux C compiler for
  `aws-lc-sys`); `Recorder` now carries `allow(dead_code)` off Windows for that job.


## Media controls and the mic button (2026-11-30)

- `media_thread_reports_volume_and_session` (opt-in): on the dev machine the real media thread
  found a paused session with Next enabled and the speakers at 100 %, unmuted; a refresh with
  nothing changed sent no new report.
- UI tests: the media row appears only when Windows reports something, the pill shows a playing
  track (not a paused one), and volume and mute update at once. With the `dictation` feature,
  the mic button with no model opens the Dictation page.
- Icon font: all 34 glyphs are present (the `icons` tests) at 12.9 KB.
- Not verified on screen; media and volume are Windows only.


## "Hey bloop" (2026-11-30)

- `wake_phrase_through_vad_and_tiny_model` (opt-in): six Windows TTS clips (two voices, padded
  with room-level silence) went through the same VAD and tiny-model pass. All three positives
  woke ("Hey bloop. Remind me at 6 to call Sam." gave the request "Remind me at 6 to call Sam")
  and none of the three negatives did ("The blue jacket…", "Hey, can you pass me the salt?").
  Each burst took about 0.7 s on 2 threads (release). The tiny model added 87 MB to the working
  set.
- `wake_listener_idle_cpu` (opt-in): 20 s of listening in a quiet room used 0.016 s of CPU
  (0.08 % of one core), opened the real microphone without errors, and produced no segments.
- Unit tests: VAD segmentation (bursts, steady hum as noise floor, long speech cut), wake-phrase
  matching (variants, fillers, misses such as "hey blueberry pancakes"). UI tests: a wake request
  is never sent by itself (quick commands run, other text fills the prompt), errors show, and
  switching it on without a model explains what to do.
- Not verified: real speech from the user's microphone (only TTS clips), noisy rooms, false-wake
  rates over long periods, the pause behaviour on screen, Linux (not supported).

### Review follow-up (2026-11-30)

- A wake request now appends to a draft instead of replacing it, and leaves edit mode (UI test
  with a draft).
- Spoken and spaced times: "remind me at 6:30 p.m. to call Sam.", "at 6 pm", "at 7.15am" and
  "at 630 pm" give the right time and text; "1830" without am/pm isn't a time (unit tests). A
  seventh TTS clip, "Hey bloop, remind me at six thirty p.m. to call Sam.", came out of tiny as
  "remind me at 630 pm to call Sam." and woke.
- `BLOOP_WAKE_MODEL=base`: 157 MB, 1.5 s per burst, and the first positive clip lost its wake
  phrase, which is why the wake pass is pinned to Fast (tiny: 87 MB, about 0.7 s, 7/7 clips).
- `NowPlaying` and `Track` carry `allow(dead_code)` off Windows; Linux still unchecked locally.

## Live activities and the dictation bubble (2026-12-01)

Checked:
- `cargo clippy --all-targets --features dictation -- -D warnings` and
  `cargo build --features dictation` pass. Toolchain here: libclang from the `libclang` PyPI
  wheel (`LIBCLANG_PATH`), CMake 4.5 and `CMAKE_GENERATOR="Visual Studio 16 2019"`, because the
  VS 2022 install has no C++ compiler.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass
  (default features).
- Unit tests in `ui/live.rs`: level-to-height mapping, voice bars rising with level and peaking
  in the middle, smoothing, the equalizer moving while playing and holding still when paused,
  the bubble outline, and which notices get a tile.
- The bubble waits for its window on first use: an action that arrives before `BubbleOpened`
  doesn't mark it shown, and it appears once the window exists.
- UI state tests: notices are tagged and looked up (and capped at six). Animation ticks run only
  while something is live, never for the sliver, and stay still with reduce motion on. The bubble
  shows only when dictating into another app, hides after transcription, and its window id is
  dropped when it closes.

Not checked yet:
- On screen: the bubble and pill were not exercised in a live dictation yet.
- The Linux cross clippy: a native dependency needs `x86_64-linux-gnu-gcc`, which isn't
  installed here, so PR CI checks Linux. The new platform functions have no-op Linux branches. Still to check in a real run: the foreground window is unchanged after the bubble
  shows (otherwise `type_text` refuses), placement in Notepad (real caret) and in Chrome
  (pointer fallback), and a monitor with a different scale.
- Screenshots of the new pill, the notification tiles and the media card.

## Slides and weather (2026-12-01)

Checked:
- fmt, clippy (`-D warnings`) and all tests pass. New UI state tests:
  - a hover-pill click opens the compact slides, and the shortcut opens the chat;
  - peeks open what they're about;
  - slides wrap with the arrow keys;
  - only the open Now slide ticks the clock or fetches weather, and a fresh reading isn't
    fetched again.
  Library tests: location and weather parsing (errors, out-of-range values, control
  characters), WMO code descriptions, and the long date.
- `cargo test --lib weather -- --include-ignored` reached both live services: ipapi.co
  returned a place, then Open-Meteo returned −1.6 °C, clear.
- Screenshots of all three slides with the dev build (`BLOOP_DEBUG_SLIDE`, scratch data
  folder, dark theme): Now with the clock and date, Music with a browser video playing, and
  Controls with the six tiles. All fit the 208 px panel.

Not checked:
- The weather on screen in the app; the Now slide was captured with weather off.
- Switching between slides and chat on screen, the light theme, and the Linux build. CI checks
  Linux.

## Bloop's voice overlay (2026-12-02)

- UI state tests (`ui::tests`):
  - A wake shows the overlay listening.
  - A quick command runs locally and Bloop says the result.
  - Any other request is held for the cancel window, and a stale timer doesn't send it. Once
    the window ends it is sent: the draft is kept and the chat stays closed. Bloop thinks,
    then talks, then the overlay moves to Done.
  - Cancel drops the request.
  - With an edit in progress, the request goes into the prompt instead.
  - A request that can't be sent (bad endpoint) shows the reason.
  - Opening the chat, a dismissal, or switching the feature off hides the overlay.
  - Every phase renders.
- In dictation builds, switching "Hey bloop" on without the Fast model starts the download
  (`wake_toggle_without_a_model_explains_and_does_not_listen`).
- Unit tests: `talk::plain` and `talk::rounded_outline`.
- On screen (Windows 11, 1920×1080 at 100 %, debug build, `BLOOP_DEBUG_TALK`): the listening,
  heard (with Cancel), thinking and finished-reply phases each showed as a dark card centred
  under the notch, with Bloop and the speech bubble, over a maximized browser that kept focus.
  The "Didn't catch that" line had already gone when its screenshot was taken, 5 s in, which
  matches its 2.6 s timeout.
- Not verified:
  - the real spoken wake → send path (needs the microphone and a dictation build);
  - `--features dictation` builds and tests (no libclang on this machine; CI runs them);
  - clicking Cancel, × and the bubble on the no-activate window;
  - the move to Done and the auto-dismiss on screen;
  - high DPI, a notch at the left or right edge (the clamp is untested), several monitors;
  - Linux (no listener there, so no overlay).

### Why it never woke, and the fix (2026-12-02)

- Diagnosis on the user's machine:
  - Settings had `wake_word` on, and the tiny model was installed.
  - Windows' microphone history (CapabilityAccessManager) had no entry for bloop.
  - The media session manager reported Brave as Playing, and the old listener paused for any
    playing session.
- `dictation::wake_tests::the_waker_hears_short_long_and_split_requests` covers short, bare,
  long (split across pieces), over-music (mid-piece) and paused-mid-request cases, plus a
  burst that doesn't start with the phrase.
- `wake_phrase_through_vad_and_tiny_model` now uses the listener's own detector settings and
  `Waker`. Release build, `--features dictation`, with the real tiny model, on Windows TTS
  clips. Each clip ran in quiet and over a synthetic music bed (a pulsing chord at about a
  third of speech level, starting 3 s before the speech and continuing 6 s after):
  - In quiet and over music, each positive clip woke and the negative clip didn't (10/10 runs).
  - The 7 s one-breath request came through whole. It had been skipped before.
  - The short request and the reminder came through over music.
- `a_wake_pauses_the_media_and_resumes_it_when_bloop_is_done` (UI state).
- `cargo clippy --all-targets -D warnings` and `cargo test` pass with and without
  `--features dictation`. libclang and CMake came from the pip wheels, with
  `CMAKE_GENERATOR="Visual Studio 16 2019"`.
- Not verified: a human voice on a real microphone, real music through speakers, Brave
  actually pausing and resuming on `TryPauseAsync` and `TryPlayAsync`, and the new badge and
  bubble look on screen.

## Notch lab and wake accuracy (2026-12-04)

- Captured the native Now, Music and Controls tabs at the small notch width, plus Now
  in light mode. The isolated Iced fixture used a sample media session and a scratch
  data directory. Verified stable tab placement, selected states, the inset cards
  and visible controls. Motion tests cover uneven frame spacing, reversal, reduced
  motion and revealing the expanded layout only when both axes have opened.
- Ran `cargo test --features dictation --test dictation wake_phrase_through_vad_and_tiny_model -- --ignored --nocapture`
  with `BLOOP_WAKE_DIR` pointing to 20 WAV files and the cached Fast model. Two Windows
  TTS voices supplied bare wakes, requests with and without a pause, quiet speech
  and near misses. Sixteen clips ran in quiet and over a synthetic music bed. The
  other four were attenuated further for the quiet-only check.
- All 20 positive runs woke and all 16 negative runs stayed idle. The old path missed
  all four quiet-only clips and falsely woke on both voices saying "Hey Black",
  "Hey Blake" and "Hey, blind" in quiet. The intermediate spelling-hinted pass still
  heard "Hey Blake" as "Hey Bloop".
- Live microphone speech, real room noise, mixed DPI and frame pacing on other
  displays were outside these fixture checks.

## Island feel (2026-12-09)

- Captured Now, Music and Controls with `BLOOP_DEBUG_SLIDE=<n> BLOOP_DEBUG_PIN=1`, before
  and after, against a copy of the user's data. `BLOOP_DEBUG_PIN` is new: a background
  launch can't take the foreground, so the debug-opened notch used to close at once.
- Burst-captured the open on screen: the width went 121 → 445 px peak → 432 px settled,
  in about 0.4 s, with the content rising in during the last third.
- Tests cover the bounded overshoot, closing without overshoot, the overshoot staying
  inside the canvas, uneven frame spacing with both damping modes, and the tab pill and
  slide shift settling and snapping under reduce motion.
- Not checked: the hover pill's bounce on screen (that needs a real pointer), the slide
  change on screen, Windows 10 font fallback, and other DPI scales.
- Hover and press glow: unit tests cover the fade in and out, the press going down
  faster than it comes back, and snapping. Not seen on screen: that needs a real pointer.
- Chat panel restyle: built and tested, but not captured on screen. The user was using
  the desktop, and their clicks dismissed the debug-opened notch.

## Now playing: art, position and motion (2026-12-09)

- `cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass
  (Windows x64).
- The ignored real-session test (`media_thread_reports_volume_and_session`) ran against
  this PC's media session. It read a timeline (202 s track, seekable) and decoded art
  (150x83 thumbnail from a browser session). A Refresh with nothing changed still sent
  nothing new. It only reads; it doesn't control playback.
- Unit tests: GSMTC tick conversion and live streams without a length; art scaling;
  extrapolation (playing, paused, past the end, rate, report age, clock skew); the
  one-second tick and the live equalizer only on the open Music slide while playing
  (not paused, not another slide, not the chat, not during a drag, not with reduce
  motion for the bars); the seek drag; the play/pause cross-fade and the mute fade
  settling and stopping frames; the skip nudge peaking between 8 and 12 px each way and
  settling at 0; reduce motion and a closed notch snapping; art uploaded once per
  picture and cleared without art; both layouts building with and without art.
- **Not seen on screen.** bloop was not launched (the user's copy was running, and
  they were using the desktop). The art's rounding, the slim sliders, the cross-fades,
  the nudge, the self-animating equalizers and the layout fitting the slide's height are
  untested visually. So are a real seek click, the tiny-skia fallback renderer drawing
  rounded images, and other DPI scales.
- Not checked: a Linux build (no Linux C toolchain here; CI covers it), and an app that
  gives Windows a web URL for its art (see architecture.md).
## Theme crossfade (2026-12-09)

- `cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass.
- Unit tests:
  - `style::tests::lerp_ends_are_the_themes`: the blend's ends equal `Tokens::new`,
    and the middle lies between them.
  - `theme_switch_crossfades_and_settles`: no frames at rest. The toggle asks for frames
    and blends steadily, 95 % of the way in 13–19 frames at 60 Hz and settled within 30,
    passing through mid values. The
    glyph dips halfway and `light()` flips there. It settles on exactly the light tokens,
    notch fill, surface and raised fill, with no more frames, then fades back to dark.
  - `theme_switch_can_reverse_mid_way`.
  - `reduce_motion_snaps_the_theme`: the switch is immediate and asks for no frames.
  - `following_windows_blends_its_switch`: an OS theme change under "Follow Windows"
    blends over frames instead of snapping.
  - `the_saved_theme_loads_without_a_crossfade`.
- Not seen on screen. bloop was not launched, because the user's installed copy was
  running and they were using the desktop. The look of the crossfade, the sun/moon
  shrink and swap, the blink, and the Settings window fading have not been checked by
  eye. The theme glyph's fixed box (16 or 18 px wide, line height 1.3) was not compared
  with the icon font's advance. The box is used at rest too, so nothing shifts during a
  fade, but the theme button could be a pixel wider or narrower than its neighbours.
## Chat micro-animations (2026-12-09)

- `cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass.
- `ui::chat_motion` unit tests check that each effect settles:
  - the send button overshoots in and leaves without bouncing back;
  - the Stop pop settles, and the same state again doesn't pop;
  - the bubble rise, the composer ghost, the reply start and the copy pop;
  - the shake peaks at 4 to 9 px, swings both ways and stops;
  - the dots peak one after another;
  - snapping ends every effect.
- `ui::appear` tests check the rest look and that scaling keeps its anchor.
- App tests in `ui.rs` drive `update` and `Message::Frame`:
  - the send button follows the field;
  - the bubble rises once and doesn't replay on a view rebuild, a tick, the reply, or
    a chat switch, and effects are keyed to their chat;
  - Retry doesn't re-rise the bubble;
  - the reply fades up once and more text doesn't restart it;
  - waiting asks for no frames of its own;
  - an error and Stop shake, but Cancel with nothing running and Quit don't;
  - the copy check clears after its own timer and ignores a stale one;
  - reduce motion snaps everything and asks for no frames.
- The tests build `chat_view` in each state: waiting with dots, mid-rise with the
  ghost, the reply starting, mid-shake, the copy check, and reduce motion. This checks
  that the view builds, not how it looks.
- **Not seen on screen.** bloop wasn't launched, because the installed copy was running
  and the user was using the desktop. None of the following was checked by eye:
  - the motion itself and the spring feel;
  - whether the veils match the surfaces (`notch_fill` in the history, the capsule
    colour in the composer), including in the light theme;
  - whether the ghost text lines up with the field's own text;
  - the layering inside the scrollable;
  - the dots' look.
  - With a very short reply, the actions row can appear while the reply is still
    rising, and its top edge is briefly under the reply's veil.
- No offscreen renderer exists here: tiny-skia is only the Windows fallback. Rendering
  frames to images would need new test code, so it wasn't done.
## Micro-animations everywhere (2026-12-09)

- `cargo fmt`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass
  (280 UI/binary tests, all library and integration tests).
- New unit tests: a disabled button neither glows nor dips; filled buttons tint toward
  the background; the switch knob slides and settles, snaps under reduce motion, and a
  new switch in the same place doesn't slide; the focus ring fades in and out and the
  focus probe sees focus; the tooltip waits out its delay, fades, and asks for frames only
  while fading (none under reduce motion); a new page rises and settles, and snaps under
  reduce motion; the hovered pill swells to compact + (6, 2), settles with no frames,
  takes the click across its whole width, keeps its words in place at every notch
  position, shrinks back when the pointer leaves (the
  region is re-cut), swells again on return, snaps under reduce motion, and a peek never
  swells.
- Not seen on screen: none of it. The user's installed copy was running and the user was
  at the desktop, so no build was launched and no pointer was simulated. Unchecked by eye:
  the tints on light, dark and accent buttons, the knob's motion and colours, the ring
  fade, the tooltip fade and rise, the page rise, the select glow, and the pill swell's
  look and its region. Ghost buttons now keep muted text under an 8 % glow where the old
  hover brightened the text on a ~12 % step, so a dark-mode Ghost hover (sidebar, "Skip
  setup") is softer than before; that wants a look on screen.

## Fixes: font, seek bar, naps and page fade (2026-12-28)

- Each bug was reproduced by a failing test before its fix:
  - `the_interface_font_is_one_windows_11_has`: words shaped at regular, semibold and bold
    all use Segoe UI Variable (skipped where SegUIVar.ttf is missing). Fixing the name alone
    left semibold on Segoe UI.
  - `closing_the_notch_or_a_new_track_drops_a_seek`. The timer for a seek without a release
    is covered by `a_seek_without_a_release_settles_by_itself`, written with the fix.
  - `media_reports_do_not_keep_bloop_awake`. `positions_the_ui_already_knows_are_not_reported`
    covers which reports are left out, and that the player's old position, read again just
    after a seek, doesn't pull the bar back.
  - `the_veil_covers_the_words_of_a_new_page` renders a page off screen with the software
    renderer and reads its pixels (Windows only, no GPU or window). The words were pure
    white under the veil before the fix.
- `cargo fmt --check`, clippy and all tests pass with and without `--features dictation`.
- On screen (Windows 11, 1920x1080 at 100 %, debug build, a copy of the user's data): Now,
  Music and chat in dark and light, Controls in dark, and the app window's Home page in both
  themes, captured with `PrintWindow`. The new font shows in regular, semibold and bold.
  Album art, position and volume came from a real browser session. Found and then fixed: a
  long title on the Music slide was cut mid-letter and pushed its equalizer out; the weather
  cloud's bottom edge was clipped and its tile looked unbalanced.
- The two fixes were checked by rendering the real Now and Music slides off screen with the
  software renderer in dark and light, not in a running bloop. Tests:
  `long_words_end_in_an_ellipsis_that_fits`, `a_long_title_leaves_room_for_what_follows` and
  `the_weather_sits_in_the_middle_of_its_tile` (it fails on the old layout).
- Not checked: anything that moves or needs a pointer (hover, theme and page fades, chat
  animations), a real seek, other page layouts and display scales, and Linux.
