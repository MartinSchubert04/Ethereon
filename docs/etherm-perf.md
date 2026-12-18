# Etherm startup speed

Goal (phases 2 and 3): Etherm should open and show everything 100x faster
than PowerShell. "Everything" means the window is up, the athanor cover is drawn (engraving,
sigil, clock, sheet, bars, card) and the prompt is ready to take a keystroke. This document has the
method, the numbers, what was tried, the floors of this machine, and the verdict.

There are two measurement sets. **Second machine** (next section, phase 3, the user's desktop) adds
the global hotkey and is the current verdict. **Notebook** (from "Verdict (notebook)" on) is the
phase 2 record and is kept as it was.

## Second machine (desktop, phase 3)

Branch `etherm-perf2`. New since the notebook: the user's profile and `splash.ps1` recognize Etherm
on this machine, a global hotkey answered by the spare (`src/hotkey.rs`), a WARP first frame, and
a faster key echo.

### Verdict (second machine)

**With the hotkey, 100x is reached at the median for all of them:** (a) first frame 129x, (b)
cover 342x, prompt on screen 399x and (c) prompt + a keystroke echoed 105x. (c) is borderline. Its
p90 is 84x, and most of its 14 ms is pwsh's own key echo (see "How close (c) is to its floor"). Without
the hotkey, a new process can't reach 100x, as on the notebook (see "Floors").

| ms, median / p90 (10 interleaved rounds) | (a) first frame | (b) cover on screen | prompt on screen | (c) prompt + key echoed |
|---|---|---|---|---|
| PowerShell in Windows Terminal (baseline, lower bounds) | 438 / 519 | 1231 / 1341 | 1436 / 1524 | 1456 / 1546 |
| 100x would need | 4.4 | 12.3 | 14.4 | 14.6 |
| **Etherm, hotkey** (spare shows on `WM_HOTKEY`) | **3.4 / 5.0 (129x)** | **3.6 / 5.1 (342x)** | **3.6 / 5.2 (399x)** | **13.9 / 17.4 (105x)** |
| Etherm, `etherm` with the spare waiting | 22 / 23 (20x) | 22 / 23 (56x) | 22 / 24 (66x) | 39 / 41 (38x) |
| Etherm, normal start (WARP first frame) | 58 / 60 (7.5x) | 58 / 60 (21x) | 692 / 716 (2.1x) | 725 / 754 (2.0x) |
| Etherm, normal start, GPU from the start (`ETHERM_WARP=0`) | 203 / 214 (2.2x) | 203 / 214 (6.1x) | 674 / 686 (2.1x) | 709 / 722 (2.1x) |
| Etherm v0.2.0 (phase 2 build), normal start | 205 / 217 | 205 / 217 | 693 / 733 | 732 / 774 |

How to read (a): it is Etherm's `first-present` (the frame handed to DWM) against WT's
window-shown time, the same comparison as on the notebook. On the hotkey path the window is shown
at 2 / 2 ms and the frame is composed on screen at 9.9 / 11.1 ms (`first-composed`, a `DwmFlush`
after the present). Being on screen adds up to one 143 Hz refresh (7 ms) for any terminal,
including WT, whose window-shown time comes before its first paint. Comparing Etherm's composed
time with WT's window-shown time anyway gives 44x for (a).

### Machine and conditions (second machine)

| | |
|---|---|
| CPU / RAM / GPU | Intel i5-12600KF (10 cores, 16 threads), 31.8 GB, NVIDIA RTX 5070 |
| OS / session | Windows 11 Enterprise 10.0.26300, **local console session** (no Remote Desktop) |
| Display | 1920x1080 at **143 Hz** |
| Power | Desktop on AC, "Maximum performance" plan |
| Security | Defender real-time on; ABA installed in alert-only mode |
| Software | Windows Terminal 1.25.3131.0, pwsh 7.6.11 (MSI), oh-my-posh 28.3.1 (MSIX), PSReadLine 2.4.5, Terminal-Icons 0.11.0 |
| Profile | The user's real profile with the Etherm blocks (`apps/etherm/bench/profile-etherm.ps1`). oh-my-posh theme with `shell_integration: true` (OSC 133) |
| Load | No cargo/rustc running during the series. CPU busy 2–5% median, 13–19% p90, in the 500 ms before each run (`busy`; Chrome and the user's apps). The user was away from the desktop |
| Windows | Etherm with `ETHERM_TEST=1` (shown no-activate at the bottom of the z-order, never in front). **Windows Terminal ran on a separate desktop** (`CreateDesktop`, `STARTUPINFO.lpDesktop`, `startbench --desktop`) because WT ignores `SW_SHOWMINNOACTIVE` and took the foreground once. A WT on a desktop that is not shown doesn't present to the screen, so its numbers are lower bounds |
| Date | 2026-12-10, 23:55–00:00 (final build `fa7dc08`) |

### Method (what is new)

- **t0.** For a process launch, t0 is the QPC right before `CreateProcess`, as on the notebook. For
  the hotkey, the bench (`startbench --hotkey <trace>`) finds the hidden spare window of the
  tested exe, attaches to its pwsh's console *before* t0, takes t0, and posts `WM_HOTKEY` to the
  spare window. `PostMessage` is what Windows does when the key is pressed, so the time from the
  physical key to `WM_HOTKEY` in the queue is not in the table. See "OS hotkey dispatch" below. The
  spare runs with `ETHERM_TEST=1`, which never registers the real hotkey, and `ETHERM_HOTKEY_TRACE`,
  which writes its phases to the trace on `WM_HOTKEY`.
- **(c)** is the same as on the notebook: the bench types an `x` into pwsh's console input right
  after t0 (hotkey) or as soon as it can attach (other variants), and (c) is the frame that shows
  `❯ x`.
- `bench/series2.ps1` runs the six variants interleaved; `bench/analyze.py` makes the table.

### Where the hotkey's 3.4 ms go (trace, final series)

| Phase | ms after `WM_HOTKEY` was posted |
|---|---|
| `WM_HOTKEY` handled | 0.4 |
| window shown (one `SetWindowPos(SWP_SHOWWINDOW)`, plus `SetForegroundWindow` outside test mode) | ~2 |
| first present: the frame built while hidden, presented again without rebuilding it | 2.6–5.3 |
| composed on screen (`DwmFlush`) | 6.5–11.3 |
| key typed at t0, echoed by pwsh in its console | 11.6–15.7 |
| echo on screen | 12.7–17.5 |

While hidden, the spare renders itself the way it will look when shown: focused, with the current
minute's clock. It refreshes the cover and the prompt clock every minute. So a press only shows
the window and presents the frame it already has. Before the cached frame, the first present took
6–9 ms.

### How close (c) is to its floor

(c) needs the shell to echo a key: PSReadLine reads it and writes `❯ x` to its console, and then the
terminal draws it. 100x means 14.6 ms from the press.

1. **Most of it is pwsh, not the terminal.** In the hotkey runs, the `x` typed at t0 is in pwsh's
   console buffer at 11.6–15.7 ms (the bench reads the buffer directly). Etherm has it on screen
   0.5–5 ms after that (`echo-fed` → `echo-shown`): ConPTY passes the paint on, Etherm waits for
   the end of the paint, builds the frame and presents it. A terminal that cost nothing would still
   be at 11.6–15.7 ms.
2. **pwsh's best case is close to the line.** A warm pwsh in Windows Terminal, typing long after the
   prompt, echoes a key in 7.4–8.3 ms (console buffer). The screen then needs the next refresh (up
   to 7 ms at 143 Hz) plus composition. So no terminal can reliably show this shell's echo in under
   ~15 ms: 100x for (c) sits at that floor, and run-to-run noise decides each run (median 105x,
   p90 84x).
3. **What was removed.** Before the 400 ms delay on the next spare, the first key took pwsh 18–22 ms
   to echo (the next spare's process, ConPTY and pwsh started in the same millisecond). Before the
   ConPTY paint wait, Etherm's share of an echo was a whole refresh longer (below).

The user can type right away anyway: ConPTY buffers keys that arrive before the shell reads them.

### OS hotkey dispatch

The hotkey rows start at `PostMessage(WM_HOTKEY)`. A real press adds the time from the key event
entering the input stream to `WM_HOTKEY` arriving in the queue. `examples/hotkeyfloor.rs` measures
it with 10 presses of F24. No keyboard has F24, and the registered hotkey swallows the key-down, so
no application sees it. Median / p90:

| | median | p90 |
|---|---|---|
| key event (`SendInput`) → `GetMessage` returns `WM_HOTKEY` | 0.154 ms | 0.236 ms |
| `PostMessage(WM_HOTKEY)` → `GetMessage` returns it (the bench's t0) | 0.018 ms | 0.050 ms |

So the OS side of a press adds about 0.14 ms, which doesn't change any number in the table. Not
included, for any terminal: the keyboard's own scan and USB polling (1–8 ms depending on the
keyboard). That comes before t0 for a shortcut or Win+R too.

### Floors (second machine)

`examples/floor.rs 15` and `bench/shell-floors.ps1 -Runs 12` (median / p90, ms from `CreateProcess`):

| Minimal program | reaches | median | p90 |
|---|---|---|---|
| empty Rust exe | `main` | 22.6 | 25.9 |
| empty Rust exe | exited | 26.0 | 28.7 |
| Win32 window + GDI `FillRect` | painted | 34.3 | 43.1 |
| window + D3D11 **hardware** device + swapchain + clear + `Present` | presented | 197.6 | 212.8 |
| — `D3D11CreateDevice` (NVIDIA driver) | done | 190.8 | 204.5 |
| same with **WARP** (software D3D11) | presented | 49.8 | 55.5 |
| — `D3D11CreateDevice(WARP)` | done | 43.8 | 50.5 |
| DirectWrite factory + system font | done | 28.0 | 31.3 |
| `cmd /c exit` | exited | 27 | 29 |
| `pwsh -NoLogo -NoProfile -c exit` | exited | 241 | 248 |

So a new process can't show anything before ~23 ms: 438 / 23 = 19x for (a) at best. The spare
reaches 22 ms. This is why only the hotkey, which doesn't start a process, gets past 100x.

### Changes measured on this machine

| Change | Result | Kept |
|---|---|---|
| **Hotkey in the spare** (`src/hotkey.rs`, `RegisterHotKey`, Ctrl+Alt+T by default) | 3.4–3.6 ms to the first frame, cover and prompt; 13.9 ms with a key echoed | yes |
| **Cached frame when the spare is shown** (present the last built frame again, no rebuild) | hotkey first present 6–9 → 2.6–5 ms | yes |
| **WARP first frame** (`render::Kind::Warp`). The hardware device takes ~190 ms on this NVIDIA driver (the notebook's Intel iGPU took ~40), WARP takes ~44. Etherm draws the first frames with WARP, prepares the GPU renderer on a thread, and switches the window to it as soon as it is ready (`Renderer::adopt`, about 14 ms on the UI thread, at ~220–320 ms) | normal start (a) and (b) 203 → 58 ms. The prompt is 18 ms later (692 vs 674 median), because WARP frames cost ~10 ms of CPU each until the switch. No blank frame at the switch (PrintWindow captures every ~13 ms during it, 4 runs, all with the full content). The spare and the hotkey keep the GPU from the start | yes |
| **Wait for the end of a ConPTY paint** (`pty::paint_edge`: OpenConsole wraps each paint in `ESC[?25l` … `ESC[?25h` and sends it in several writes ~3 ms apart; Etherm waits up to 6 ms for the closing edge instead of presenting the first piece and the rest a refresh later) | steady-state key echo on screen 17–18 → 10–11 ms | yes |
| **Highlight cache** (`highlight.rs`, spans per row text) and skipping rows with no plain text | `view::build` 3.15 → 0.2–0.3 ms per frame; first build ~4 → 1.5 ms | yes |
| **Next spare starts 400 ms after a show** (not at once) | its process, ConPTY and pwsh start no longer compete with the first key: hotkey (c) 20 / 30 → 16 / 21 ms, first frame 4 / 7 → 3 / 4 ms (8 runs each, alternating blocks). The next spare is ready ~400 ms later, which nobody notices | yes |
| **GPU switch on a message** (`WM_GPU_READY`) instead of the next 250 ms tick | fewer WARP frames before the switch: prompt +30 → +17 ms against GPU-from-the-start (8 paired runs, noisy) | yes |
| **Spare releases its pipe before starting the next one** (`spare::retire`) | fixes a bug: after a show, the next spare failed to own the pipe | yes |
| Cached `oh-my-posh init` under Etherm (in the user's profile) | see the profile copy in `bench/profile-etherm.ps1`; the cache copies oh-my-posh's session cache file to the new session id (a new id without it rendered oh-my-posh's default theme) | yes |

### The hotkey: behaviour

- `etherm --resident` registers the hotkey, configured in `%USERPROFILE%\.config\etherm\hotkey`
  (first non-comment line) or `ETHERM_HOTKEY`, and **Ctrl+Alt+T** if neither is set. `off` disables
  it. It must not collide with Ethereon's Ctrl+Shift+Alt+T.
- A press shows the spare with its frame and takes the foreground (the thread that receives
  `WM_HOTKEY` may call `SetForegroundWindow`). The shown window then releases the spare pipe and
  starts the next spare.
- The shown window keeps the hotkey registration until the next spare is ready and asks for it
  (`WM_GIVE_HOTKEY` / `WM_TAKE_HOTKEY`). A press in that gap opens a normal `etherm`, which hands
  off to a spare if there is one. **Every press opens a new window** (like `wt -w new`); it doesn't
  bring back an existing one.
- If another program holds the combination, the spare retries (every 250 ms, then every 5 s) and
  shows one message naming the file to change.
- `etherm --autostart=on` writes `"<etherm.exe>" --resident` to `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
  (value `Etherm`), and `--autostart=off` removes it. It is not enabled on this machine.

### Left open (second machine)

- **Spare memory** was not trimmed (about 310 MB working set, measured on the notebook). Trimming the
  working set of a hidden spare would make the hotkey's first frame page memory back in. It was not
  measured, so it was not done.
- **A pre-built WARP frame for the normal start.** WARP rasterizes the cover in ~10 ms per frame.
  Fewer frames before the GPU switch, or a smaller first frame, could win back the 18 ms that the
  prompt loses.
- **The first key after a show** is pwsh's 11–16 ms. Making it faster is up to PSReadLine, or a shell
  kept warm by typing into it, which would change its state and was not tried.

## Shader warm-up

Etherm 0.18, December 2026, same desktop (debug builds, other agents compiling on the machine at the same
time). A design's overlay is HLSL compiled at runtime with `D3DCompile` (fxc); a shader that is not in the
disk cache (`cover/shader_cache.rs`) made the tab show the cover without its drawing for seconds, and in
Settings each design you passed queued a compile that was never cancelled.

### What was built

- **Background warm-up** (`cover/warm.rs`): one thread per process compiles every design in every render
  mode into the disk cache, one shader at a time, at the lowest thread priority and with EcoQoS (efficiency
  cores). Order: the cover's overlay in its mode, the live overlay, the cover design, then every other
  design and mode. It starts 5 s after `overlay::prewarm` (the first pane is up by then), at once when
  Settings opens, and 2 s after anything changes under `designs\` (`FindFirstChangeNotification`). Before
  each compile it waits while a tab is compiling something it needs now, while the CPU is over 50% busy
  (`GetSystemTimes`, 250 ms), while a full-screen app runs (`SHQueryUserNotificationState`) and in battery
  saver. Cached shaders are skipped (a file check, not read into memory). One process at a time per cache
  folder (named mutex), so Ethereon's host, standalone windows and the spare don't repeat the work.
- **Priority between requests** (`shader_cache::Ctx`): a tab that needs a shader the background is compiling
  waits for that compile and raises its thread to normal priority. A tab's compile waits 0.3 s before
  starting and doesn't start if no tab wants that design any more (`overlay.rs`: each load knows the tabs
  waiting for it; Settings checks the config once per 250 ms tick, so a design seen for one tick is dropped).
  One that already started goes on at the lowest priority and still ends in the cache.
- **Cache size**: by bytes, not files: up to 64 MB, least recently used first (reading a file renews its
  date), never what the running process uses or the chosen designs. All 21 of the user's designs in their 4
  modes are 61 shaders and 2.9 MB, so this is ~20x headroom (several palettes, edited versions, live
  overlays). Before: the newest 256 files by creation date, so the daily design could be pushed out by a
  sweep.

### Results

Scratch `ETHERM_CONFIG_DIR` with copies of the user's 21 designs, cache deleted before each run, times from
`ETHERM_STARTUP_TRACE` (`overlay-installed` after the change), one run each:

| | before (0.18.0) | after |
|---|---|---|
| A design shown for the first time in an open tab (config switched to it, like a new tab with it), `detonation` | 4046 ms | 375 ms |
| same, `ronin` (the slowest shader, 10–26 s alone) | 10201 ms | 664 ms |
| Settings → Cover → Design list, 4 designs down 100 ms apart, landing on `valley`: last key to its art | 4465 ms | 156 ms (cache warmed) |
| same, Settings opened 10 s after a cold start (the warm-up has barely begun) | 4465 ms | 3845 ms |

"After" assumes the warm-up has finished: on a cold cache it took **246 s** for 59 shaders, using 0.59 of one
core on average (process CPU time over that period; 16 threads on this machine). The remaining ~0.3–0.6 s
of a first show is the 250 ms config poll, opening the design's images and the upload. With the cache
already filled, a later start compiles nothing (no `shader warm-up` line in the events log).

The cold Settings case only gains what cancellation gives: the compile of the landed design itself is the
floor. In both builds the passed designs were coalesced by the 250 ms tick into one intermediate load; before,
it compiled to the end at normal priority; now it is cancelled if it was seen for one tick, or demoted.

### Compile flags and DXC (measured, not changed)

`cargo test -p etherm compile_bench -- --ignored --nocapture` (all 61 shaders of the user's designs, serial):

| flags | total | median | max (ronin) | bytecode |
|---|---|---|---|---|
| `OPTIMIZATION_LEVEL3` (what Etherm uses) | 174.5 s | 0.21 s | 26.0 s | 1x |
| `OPTIMIZATION_LEVEL1` (default) | 175.4 s | 0.23 s | 24.6 s | 1x |
| `OPTIMIZATION_LEVEL0` | 171.6 s | 0.22 s | 23.7 s | ~1x |
| `SKIP_OPTIMIZATION` | 42.2 s | 0.12 s | 5.3 s (ronin 2.6 s) | ~2x |
| `OPTIMIZATION_LEVEL3 \| SKIP_VALIDATION` | 171.6 s | 0.24 s | 23.0 s | 1x |

- The optimization level and skipping validation change nothing: fxc's time goes to unrolling and flattening
  the designs' loops, which it does at every level. Only `SKIP_OPTIMIZATION` is faster (4x overall, 10x for
  ronin), with twice the bytecode.
- Its cost on the GPU: `--check-design` at 164x46 drew ronin, crypt, detonation, sailboat, paladin and
  skyship at 1.03–1.13 ms per overlay frame with either flag (second run of each). That number is dominated by
  the debug build's CPU side, so it only shows nothing is badly worse; a GPU-timestamp measurement was not
  done. Not adopted. A possible next step: compile a cache miss with `SKIP_OPTIMIZATION` to show it in a few
  seconds, and let the warm-up replace it with the optimized one for the next tab.
- `d3dcompiler_47` compiles in parallel (8 shaders: 37.2 s one after another, 23.3 s on 8 threads, about the
  slowest one alone), so passed designs never made the landed one wait on a lock; they only took cores.
- At the background pace (lowest priority + EcoQoS) the slowest shader took 23.5 s against 17.6 s at normal
  priority (1.3x).
- **DXC** doesn't apply: it emits DXIL (shader model 6), which Direct3D 11 can't load. Etherm would need
  Direct3D 12 for it.

### Left open

- A design used only as a live overlay is warmed in its default mode (what the live lane uses) along with
  every other mode; nothing is skipped by role.
- Cover image shaders (`anim.rs`, the transitions of the cover's own layers) are not warmed: none of the
  user's designs has one, and they start 1.5 s after the tab opens anyway.
- A process that doesn't hold the warm-up mutex doesn't warm its own palette if it differs from the owner's
  (only with per-profile color schemes); it retries every 10 s and does it once the owner is done.

## Verdict (notebook)

Measured on branch `etherm-perf` rebased on `origin/etherm` at **4c1980b** (the merged terminal look).

**100x was not reached, and it cannot be reached on this machine by a terminal that is started as a new process.**
The numbers below are medians of 10 interleaved runs per variant. The baseline is Windows Terminal + pwsh with the original profile.

| | (a) first frame | (b) cover on screen | (c) prompt ready, key taken |
|---|---|---|---|
| PowerShell in Windows Terminal (baseline, lower bounds) | 610 ms | 1962 ms | 2219 ms |
| Etherm, normal start (this branch + profile block) | 113 ms (**5.4x**) | 113 ms (**17x**) | 1275 ms (**1.7x**) |
| Etherm, spare already waiting (`etherm --resident`) | 34 ms (**18x**) | 34 ms (**58x**) | 102 ms (**22x**) |
| Etherm before this work (upstream 4c1980b) | 248 ms | ~248 ms | 4110 ms |
| 100x would need | 6 ms | 20 ms | 22 ms |

Just creating a process on this machine takes 33 ms (median) before `main()` runs. A new Etherm cannot show anything sooner than that, so the best possible ratios for a new process are 18x for (a), 59x for (b) and 67x for (c). The proof is below. To go past them, the keystroke that opens the terminal has to reach a process that is already running (a global hotkey in the spare): see "Left on the table".

## Machine and conditions (notebook)

| | |
|---|---|
| CPU / RAM / disk | Intel i7-13700H (20 threads), 16 GB, SK Hynix NVMe SSD, Intel UHD graphics |
| OS | Windows 11 Pro 10.0.26300 |
| Display | **The session was a Remote Desktop session** (`rdp-tcp#0`) at least for the final series: one 1920x1080 display at **32 Hz**. Both terminals render through it the same way; Etherm paces frames to the display (one frame every 31 ms), which adds up to 31 ms to every `-shown` mark after the first frame. Found at the end (the `SESSIONNAME` variable the agent inherited still said `Console`), so it is not known which earlier runs were local |
| Power | **On battery** (Balanced plan). Battery clocks are lower and Windows applies EcoQoS more aggressively; numbers on AC would be lower for every row |
| Security | An EDR agent hooks every process creation (adds tens of ms to each `CreateProcess`, more for a new exe) |
| Load | Other agents were compiling in parallel. The bench records CPU busy % in the 500 ms before each run (`busy`); runs are interleaved so the noise falls evenly on every variant |
| Software | Windows Terminal 1.25.3131.0, pwsh 7.7.1 (MSIX), oh-my-posh 29.31.1 (MSIX), PSReadLine 2.4.5, Terminal-Icons 0.11.0 |
| Windows | **Never in the foreground.** Test windows must not take focus or cover the user's work: Etherm runs with `ETHERM_TEST=1` (shown with `SW_SHOWNOACTIVATE` at the bottom of the z-order), Windows Terminal and conhost are launched with `SW_SHOWMINNOACTIVE`. No foreground run was done (decided by the coordinator). A minimized WT doesn't paint, but the console-buffer times don't depend on painting. The background windows matter for EcoQoS: Windows throttles background work, and Etherm opts its shell out of that explicitly (see below). So a foreground Etherm should be no slower than these numbers, and a foreground WT may be somewhat faster than its minimized runs |
| Cold vs warm | Not admin, so the standby list cannot be purged: there are no true cold-disk runs. "First run" below means the first launch of a freshly built exe (the EDR scans it: +250–300 ms). Everything else is warm |

## Method

`apps/etherm/examples/startbench.rs` launches the terminal and times it from t0 = `QueryPerformanceCounter` right
before `CreateProcessW`:

- **Window**: an out-of-context WinEvent hook (`EVENT_OBJECT_SHOW`) records when the new top-level
  window of the given class appears.
- **Console**: as soon as the shell process exists (child of the launched process or of the window
  owner), the bench attaches to its console (`AttachConsole`), types an `x` into its input buffer
  (`WriteConsoleInputW`, like someone typing the moment the window opens) and polls the visible
  buffer every 1 ms for: the cover (`The card of the day`), the prompt (`❯ `) and the echo
  (`❯ x`: PSReadLine read the key and drew it, i.e. the prompt is ready and took a keystroke).
  This is what the shell wrote to its console; a terminal shows it later, so for Windows Terminal
  it is a **lower bound** of what the user sees. Earlier pixel-based runs (before the no-focus rule)
  put WT's on-screen prompt 0.5–0.9 s after the console prompt.
- **Etherm trace**: `ETHERM_STARTUP_TRACE=file` makes Etherm append `<qpc> <phase>` lines (same
  clock as t0, `src/trace.rs`), including `<text>-fed` (the text entered the emulator) and
  `<text>-shown` (the first presented frame that contains it). So for Etherm the times are what is
  on screen, not a lower bound.
- **Profile**: `bench/profile-marks.ps1` loads the real profile with QPC marks between its parts
  (same clock, via `[Diagnostics.Stopwatch]::GetTimestamp()`).

Metrics in the tables:

| | Windows Terminal | Etherm |
|---|---|---|
| (a) first frame | window shown (lower bound: WT paints later) | `first-present` |
| (b) cover on screen | cover complete in the console (lower bound) | `cover-shown` |
| (c) prompt ready, keystroke taken | `x` echoed after the prompt in the console (lower bound) | `echo-shown` |

Medians and p90 (nearest rank) over interleaved runs (`bench/series.ps1`, `bench/analyze.py`).

## Results

Final series: 10 rounds, each running the six variants once in the same order (`bench/series.ps1`), on
battery (62% → 57%, Balanced), CPU busy 46–49% median before each run (other agents compiling).
Times are in ms from `CreateProcess`, shown as median / p90.

| Variant | (a) first frame | (b) cover | prompt drawn | (c) prompt + key |
|---|---|---|---|---|
| `wt-orig`: WT, original profile | 610 / 648 ¹ | 1962 / 2014 ² | 2180 / 2257 ² | 2219 / 2288 ² |
| `wt-block`: WT, profile with the etherm-perf block | 604 / 631 ¹ | 1689 / 1743 ² | 1946 / 1987 ² | 1988 / 2031 ² |
| `etherm-base`: upstream Etherm (4c1980b), original profile | 248 / 263 ³ | ~248 ³ | 4006 / 4088 | 4110 / 4196 |
| `etherm-off`: this branch, original profile | 114 / 124 | 114 / 124 | 1722 / 1798 | 1791 / 1865 |
| `etherm`: this branch + profile block | 113 / 116 | 113 / 116 | 1210 / 1239 | 1275 / 1306 |
| `spare`: `etherm` handing off to a waiting spare | 34 / 38 | 34 / 38 | 34 / 38 | 102 / 131 ⁴ |

¹ Window shown, not painted: a lower bound for WT.
² Text in the console buffer: a lower bound. Earlier pixel runs put WT's screen 0.5–0.9 s later.
³ The upstream build has no trace, so the time is when the window was shown. Its first frame, which already contains the cover, comes a few ms later.
⁴ The bench types the key only after it has found the shell and attached to its console (41 ms). The key reached the grid at 54 ms, and the frame with it was presented one 32 Hz interval later.

Etherm's trace, `etherm` variant (medians, ms). The critical path is in **bold**:

| Phase | ms | thread |
|---|---|---|
| **process start → `main`** | **21** | kernel + EDR |
| config loaded, shell thread started | 24–25 | main |
| **window created** | **31** | main |
| cover rendered / fed into the grid | 45 / 47 | cover, pty-spawn |
| ConPTY created | 58 | pty-spawn |
| **D3D device** | **71** | renderer |
| shaders (precompiled), D2D, embedded fonts, fonts, atlas, UI atlas | 72–83 | renderer |
| **swapchain attached, renderer ready** | **86** | main |
| **frame built (`view::build`)** | **90** | main |
| **glyphs rasterized (cover, `glyphs.rs` + DirectWrite)** | **97 → 112** | main |
| **first present, cover on screen**, window shown | **113** | main |
| pwsh process created | 117 | pty-spawn |
| first byte from pwsh | 127 | pty-read |
| prompt in the grid / on screen | 1205 / 1212 | |
| key echoed in the grid / on screen | 1245 / 1276 | |

Etherm before this work, same machine, earlier rebase (cover branch, median of 4). The shell
was created after the window, the shaders were compiled at runtime, and everything ran on the main
thread: `d3d-device` 77, `shaders` 116, `atlas` 127, `conpty-created` 140, `shell-process` 232,
`first-present` 266, prompt 3.8–4.5 s.

## Where the time goes

### PowerShell (the baseline)

Profile marks inside Windows Terminal, original profile (ms from launch, medians of 4):

| Step | ms | cost |
|---|---|---|
| WT window shown | ~730 | |
| pwsh process exists | ~590 | |
| profile starts running (.NET runtime, host, PSReadLine) | ~1030 | ~440 |
| encoding block + `chcp 65001` | | ~120 |
| `oh-my-posh init pwsh` + loading its script | | ~350 |
| PSReadLine colors, key handlers | | ~10 |
| greeting (`splash.ps1`, Clear-Host) | | ~380 |
| first prompt (oh-my-posh.exe renders it) | | ~150–165 |
| prompt in the console | ~2600–2800 | |

Terminal-Icons loads on idle, after the prompt, so it costs nothing here.

### Etherm before this work (upstream, same commit)

The shell already started after the window; the cover is drawn natively (no `splash.ps1`), and the
profile skips `Clear-Host` and the greeting under Etherm. What was left: everything ran one after
another on the main thread (window, D3D device ~45 ms, runtime shader compile ~35 ms, fonts,
atlas, ConPTY, `CreateProcess` of pwsh), and pwsh ran **2–3x slower than in Windows Terminal**.

### Why pwsh was slower in Etherm: EcoQoS

Windows 11 puts processes that have no visible foreground window of their own on "efficiency mode"
(EcoQoS: low clocks, E-cores), especially on battery. A pwsh under ConPTY is such a process, and so
is one in a minimized conhost; Windows Terminal's isn't. Same command, minimized conhost, three
runs each:

| `pwsh -NoLogo -NoProfile` to prompt | ms |
|---|---|
| default | 1938, 1688, 1659 |
| `SetProcessInformation(ProcessPowerThrottling, EXECUTION_SPEED off)` on the shell | 1024, 525, 577 |

Ruled out on the way (all measured): console polling interval (0.5 vs 20 ms), environment
variables (`PSModulePath`, `POWERSHELL_DISTRIBUTION_CHANNEL`, a clean environment from
`CreateEnvironmentBlock`), the MSIX app-execution alias vs the package path vs the MSI pwsh, and the
ConPTY build.

## What was tried

| Change | Result | Kept |
|---|---|---|
| **Shell out of EcoQoS** (`pty::full_speed` on pwsh right after `CreateProcess`, and on Etherm itself) | pwsh to prompt ~3x faster in the minimized/background case; Etherm prompt 3.8–4.5 s → ~1.7–2.2 s | yes |
| **Shell spawned first, on its own thread** (`pty::spawn` returns at once; ConPTY + `CreateProcess` + the cover feed run on `pty-spawn`; `session::Target` queues the wake messages until the window exists) | `CreateProcess` of pwsh (50–110 ms with the EDR) leaves the first-frame path; the shell starts ~100 ms earlier | yes |
| **Renderer prepared on a thread while the window is created** (`Renderer::prepare` = device, shaders, D2D, DirectWrite, embedded fonts, atlas, UI atlas; `Prepared::attach(hwnd)` = swapchain) | window creation (~10 ms) overlaps the device; first present ~266 → ~110 ms together with the rest of this table | yes |
| **Shaders compiled at build time** (`build.rs` calls `D3DCompile` from `d3dcompiler_47.dll` via raw-dylib for both pairs, `vs/ps` and `qvs/qps`; runtime compile only as fallback) | −33 to −37 ms on the critical path (`shaders` phase 33–37 ms → <1 ms) | yes |
| Highlighter regexes compiled on a thread | a few ms off the main thread | yes |
| **Frame pacing from the display mode** (`EnumDisplaySettingsW`) instead of `DwmGetCompositionTimingInfo` | At the time DWM reported 32 Hz while the display mode was faster, so every frame after the first waited up to 31 ms. The prompt reached the screen 15–30 ms after it reached the grid, and that dropped to 7–12 ms. Over Remote Desktop (the final series) both report 32 Hz, so the change makes no difference there | yes |
| **Profile block** (`bench/profile-block.ps1`, at the top of the user profile, between `# >>> etherm-perf` and `# <<< etherm-perf`; backup in `Microsoft.PowerShell_profile.ps1.bak-etherm-perf`) | see below | yes |
| — cached `oh-my-posh init` | `oh-my-posh init pwsh` launches oh-my-posh.exe twice (the init line, and inside its script `print secondary` for the `>>` prompt), 250–400 ms each under the EDR and EcoQoS. The block keeps a copy of the init script with the secondary prompt already written in, keyed by theme and palette, reuses it with a fresh `POSH_SESSION_ID`, and regenerates it on a background runspace after the first prompt (so an oh-my-posh update is picked up by the next session). OMP init ~650–900 → ~120 ms | yes |
| — skip `chcp 65001` | `[Console]::InputEncoding/OutputEncoding` already call `SetConsoleCP/SetConsoleOutputCP`; the block turns that one call into a no-op | yes (a few tens of ms, inside the noise) |
| — `Ctrl+Alt+Shift+F12` redraws the prompt (Etherm only) | used by the spare to refresh its prompt clock | yes |
| **Spare / resident Etherm** (`etherm --resident`, `src/spare.rs`) | see below | yes, opt-in |
| Avoid `Clear-Host` | already done upstream under Etherm (cover agent) | — |
| Instant prompt (cached prompt drawn by Etherm while pwsh loads, keys buffered) | **not built.** ConPTY already buffers keys typed before the prompt, so it would only change what is painted, not when the shell can act; the athanor rprompt has a clock and git state that would be painted stale; and the spare gives the real prompt in less time. | no |
| Static CRT, fewer DLLs, fewer `windows` features | not worth it: process start to `main` is 15–20 ms warm, the same as an empty Rust exe (floor below); the time is in the kernel and the EDR, not in Etherm's imports | no |
| Fewer font fallback lookups, atlas preloading | fonts are now in-memory collections (`embedded()`, 3–5 ms on the renderer thread, overlapping the D3D device). Rasterizing the cover glyphs takes 12–16 ms after the renderer is ready (`draw-start` → `raster`); moving it earlier would need CPU rasterization in parallel with device creation | left on the table |

### The spare (resident) Etherm

`etherm --resident` builds a whole Etherm with its window hidden: renderer, cover, pwsh started and
sitting at its prompt. It listens on a named pipe (`\\.\pipe\etherm-spare-<session>-<user>`, local
clients only, first instance only). A plain `etherm` (no arguments) first tries that pipe; if a
spare answers, the spare shows its window (with `AllowSetForegroundWindow` from the launcher so it
may take the foreground) and the launcher exits. The shown window then launches the next spare.
While hidden, the spare refreshes its cover (clock, bars, card) and its prompt clock once a minute.
`etherm --resident=off` closes it; `ETHERM_NO_SPARE=1` makes a launch ignore it.

Cost of accepting it: one hidden Etherm + one pwsh + one OpenConsole running all the time
(measured: Etherm 156 MB working set / 154 MB private, pwsh 144 / 69 MB, OpenConsole 11 / 2 MB; about **310 MB working set, 225 MB private** in total), one oh-my-posh run per minute while idle, and the new tab's shell carries the
environment from when the spare started (like a shell started before you changed a variable). The
spare is not started automatically: it needs `etherm --resident` once (for example at logon).

Recommendation: **accept it if opening a terminal instantly matters to the user.** It is the only
way to get below the shell's own startup time (1.2 s with this profile). It costs about a quarter of a
gigabyte of a 16 GB machine. It is opt-in and fails safe: with no spare, `etherm` starts normally.
Without it, the normal start is already 1.7x faster than Windows Terminal to a usable prompt and
17x faster to the cover.

## Floors

`apps/etherm/examples/floor.rs` measures the bare minimum of each step on this machine, from t0 =
QPC before `CreateProcess` (15 runs each, median / p90, ms):

| Minimal program | reaches | median | p90 |
|---|---|---|---|
| empty Rust exe | `main` | 33 | 52 |
| empty Rust exe | process exited (seen by parent) | 36 | 56 |
| Win32 window + GDI `FillRect` | painted | 55 | 99 |
| window + D3D11 device + swapchain + clear + `Present` | presented | 99 | 142 |
| — of which `D3D11CreateDevice` | | ~40 | |
| DirectWrite factory + system font lookup | done | 51 | 63 |

Shells, from `CreateProcess` to exit (`bench/shell-floors.ps1`, 10 interleaved runs, no window):

| Command | median | p90 |
|---|---|---|
| `cmd /c exit` | 36 | 37 |
| `pwsh -NoLogo -NoProfile -c exit` | 343 | 363 |
| same, EcoQoS turned off on it | 334 | 347 |

And a terminal with a bare shell: Etherm running `pwsh -NoLogo -NoProfile`, 10 runs. The prompt
was on screen at **582 / 610** ms and the typed key at **700 / 792** ms. That is the floor of (c) for any
terminal that starts a new pwsh, before any profile code runs.

## Proof: why 100x is not reachable here

100x the baseline means (a) ≤ 6 ms, (b) ≤ 20 ms, (c) ≤ 22 ms, measured from the moment the
terminal is launched. These are the baseline's console times, which are lower bounds. With WT's
on-screen times (0.5–0.9 s later), (c) ≤ 27–31 ms.

1. **No new process gets there.** On this machine, `CreateProcess` to `main()` of an empty Rust
   exe takes 33 ms median (52 p90; `floor.rs`). The EDR agent accounts for part of that. Anything that starts with a new process,
   such as clicking a shortcut, running `etherm` or `wt`, can't paint before 33 ms. The best possible ratios are:
   (a) 610 / 33 = **18x**, (b) 1962 / 33 = **59x**, (c) 2219 / 33 = **67x** (and 2700–3100 / 33
   = 82–94x against WT's screen). All of them are under 100x even if everything after `main()` took zero time.
   The spare reaches **34 ms** for (a) and (b), 1 ms above that floor. Its (c) of 102 ms comes from the bench's attach
   time and the 32 Hz frame pacing of this remote session, not from the shell.
2. **Without a process that is already running, the shell sets the limit.** pwsh with no profile at all
   needs 334–343 ms just to start and exit. Inside a terminal it puts a prompt on screen at 582 ms and
   echoes a key at 700 ms. This profile's prompt also comes from oh-my-posh.exe
   (another process, 250–400 ms under the EDR, once per prompt). So for a terminal that starts a new shell, (c) can never beat
   2219 / 700 = **3.2x**. With the user's prompt, the measured 1275 ms gives 1.7x.
3. **A GPU renderer has a floor too.** A bare window + D3D11 device + clear + `Present` takes 99 ms
   (device creation alone is about 40 ms). Etherm's first frame with the whole cover takes 113 ms, 14 ms above that
   floor. Of those 14 ms, 12–16 ms is rasterizing the cover's glyphs. A GDI window paints in 55 ms, so even a GDI
   terminal would reach (a) 610 / 55 = 11x at most.

So 100x needs no `CreateProcess` at all on the hot path. The spare would have to own the
"open a terminal" hotkey itself and show its window in one frame (5–10 ms with the window and the
frame already built). That would give about 2219 / 10 ≈ 200x for (c). This was not built: see below.

## Left on the table

- **Global hotkey in the spare** (the only path to 100x): the spare registers the hotkey with
  `RegisterHotKey`. A press shows the pre-built window, and the next spare is built in the background. Expected: one
  frame, 5–10 ms. Ethereon already has `hotkey.rs`. Etherm has no hotkey yet, and this changes how the user opens
  the terminal, so it is a product decision.
- **Glyph rasterization off the critical path** (12–16 ms of the 113 ms first frame). The cover glyphs could be
  rasterized on the CPU (DirectWrite glyph runs + `glyphs.rs`) while the D3D device is created, and
  uploaded to the atlas when it exists.
- **A GDI or blank first frame before D3D** (the floor is 55 ms instead of 99). It only helps (a), because the
  cover still needs the atlas.
- **The oh-my-posh prompt** (250–400 ms per prompt, every prompt, not just the first). oh-my-posh's
  `serve` daemon or streaming mode could avoid one process launch per prompt. A native prompt could too. That is a change to
  the user's prompt setup, not to Etherm.
- **EcoQoS on the shell's children**: Etherm turns it off for pwsh, but oh-my-posh.exe, which pwsh launches, can still be
  throttled while the window is in the background.
- **pwsh runtime start** (about 500 ms in a terminal): only avoidable with a warm shell, which is what the spare is.
- **Instant prompt**: deliberately not built (see the table above).
- **Pre-decompressed TTFs instead of woff2**: the in-memory collections cost 3–5 ms. They are built on the
  renderer thread while the D3D device dominates that thread, so they are not on the critical path today.
- **Upstream fix to keep**: Etherm now exits with `TerminateProcess` after the window is gone.
  With `ExitProcess`, a DLL's unload sometimes hung forever. The process then stayed with one thread,
  could not be killed (`taskkill` says there is no running instance) and locked `etherm.exe` until reboot.
  It happened to other branches' debug builds on this machine too. Six such leftovers from this
  work's early runs (no windows) are still listed in Task Manager and will go away at the next reboot.

## Files

- `apps/etherm/examples/startbench.rs`: the bench (no focus stealing, console polling, trace marks).
- `apps/etherm/examples/floor.rs`: the floors.
- `apps/etherm/bench/series.ps1`, `bench/analyze.py`: the final interleaved series and its tables.
- `apps/etherm/bench/series2.ps1`: the second machine's series (WT on a separate desktop, hotkey).
- `apps/etherm/examples/hotkeyfloor.rs`: OS hotkey dispatch time.
- `apps/etherm/src/hotkey.rs`: hotkey parsing, registration and autostart.
- `apps/etherm/bench/profile-marks.ps1`: profile breakdown; `bench/profile-block.ps1`: copy of the profile block.
- `apps/etherm/src/trace.rs`: `ETHERM_STARTUP_TRACE`.
- `apps/etherm/src/spare.rs`: the spare.
- `apps/etherm/src/cover/warm.rs`, `cover/shader_cache.rs`: the shader warm-up and cache; the
  `compile_bench` test in `warm.rs`.
