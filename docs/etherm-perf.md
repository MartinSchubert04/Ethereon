# Etherm startup speed

Goal (workstream C of `docs/ETHERM-PLAN.md`): Etherm should open and show everything 100x faster
than PowerShell. "Everything" means the window is up, the athanor splash is drawn (engraving,
sigil, clock, sheet, bars, card) and the prompt is ready to take a keystroke. This document has the
method, the numbers, what was tried, the floors of this machine, and the verdict.

Measured on branch `etherm-perf` rebased on `origin/etherm` at **4c1980b** (the merged terminal look).

## Verdict

**100x was not reached, and it cannot be reached on this machine by a terminal that is started as a new process.**
The numbers below are medians of 10 interleaved runs per variant. The baseline is Windows Terminal + pwsh with the original profile.

| | (a) first frame | (b) splash on screen | (c) prompt ready, key taken |
|---|---|---|---|
| PowerShell in Windows Terminal (baseline, lower bounds) | 610 ms | 1962 ms | 2219 ms |
| Etherm, normal start (this branch + profile block) | 113 ms (**5.4x**) | 113 ms (**17x**) | 1275 ms (**1.7x**) |
| Etherm, spare already waiting (`etherm --resident`) | 34 ms (**18x**) | 34 ms (**58x**) | 102 ms (**22x**) |
| Etherm before this work (upstream 4c1980b) | 248 ms | ~248 ms | 4110 ms |
| 100x would need | 6 ms | 20 ms | 22 ms |

Just creating a process on this machine takes 33 ms (median) before `main()` runs. A new Etherm cannot show anything sooner than that, so the best possible ratios for a new process are 18x for (a), 59x for (b) and 67x for (c). The proof is below. To go past them, the keystroke that opens the terminal has to reach a process that is already running (a global hotkey in the spare): see "Left on the table".

## Machine and conditions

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
  buffer every 1 ms for: the splash (`The card of the day`), the prompt (`❯ `) and the echo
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
| (b) splash on screen | splash complete in the console (lower bound) | `splash-shown` |
| (c) prompt ready, keystroke taken | `x` echoed after the prompt in the console (lower bound) | `echo-shown` |

Medians and p90 (nearest rank) over interleaved runs (`bench/series.ps1`, `bench/analyze.py`).

## Results

Final series: 10 rounds, each running the six variants once in the same order (`bench/series.ps1`), on
battery (62% → 57%, Balanced), CPU busy 46–49% median before each run (other agents compiling).
Times are in ms from `CreateProcess`, shown as median / p90.

| Variant | (a) first frame | (b) splash | prompt drawn | (c) prompt + key |
|---|---|---|---|---|
| `wt-orig`: WT, original profile | 610 / 648 ¹ | 1962 / 2014 ² | 2180 / 2257 ² | 2219 / 2288 ² |
| `wt-block`: WT, profile with the etherm-perf block | 604 / 631 ¹ | 1689 / 1743 ² | 1946 / 1987 ² | 1988 / 2031 ² |
| `etherm-base`: upstream Etherm (4c1980b), original profile | 248 / 263 ³ | ~248 ³ | 4006 / 4088 | 4110 / 4196 |
| `etherm-off`: this branch, original profile | 114 / 124 | 114 / 124 | 1722 / 1798 | 1791 / 1865 |
| `etherm`: this branch + profile block | 113 / 116 | 113 / 116 | 1210 / 1239 | 1275 / 1306 |
| `spare`: `etherm` handing off to a waiting spare | 34 / 38 | 34 / 38 | 34 / 38 | 102 / 131 ⁴ |

¹ Window shown, not painted: a lower bound for WT.
² Text in the console buffer: a lower bound. Earlier pixel runs put WT's screen 0.5–0.9 s later.
³ The upstream build has no trace, so the time is when the window was shown. Its first frame, which already contains the splash, comes a few ms later.
⁴ The bench types the key only after it has found the shell and attached to its console (41 ms). The key reached the grid at 54 ms, and the frame with it was presented one 32 Hz interval later.

Etherm's trace, `etherm` variant (medians, ms). The critical path is in **bold**:

| Phase | ms | thread |
|---|---|---|
| **process start → `main`** | **21** | kernel + EDR |
| config loaded, shell thread started | 24–25 | main |
| **window created** | **31** | main |
| splash rendered / fed into the grid | 45 / 47 | splash, pty-spawn |
| ConPTY created | 58 | pty-spawn |
| **D3D device** | **71** | renderer |
| shaders (precompiled), D2D, embedded fonts, fonts, atlas, UI atlas | 72–83 | renderer |
| **swapchain attached, renderer ready** | **86** | main |
| **frame built (`view::build`)** | **90** | main |
| **glyphs rasterized (splash, `glyphs.rs` + DirectWrite)** | **97 → 112** | main |
| **first present, splash on screen**, window shown | **113** | main |
| pwsh process created | 117 | pty-spawn |
| first byte from pwsh | 127 | pty-read |
| prompt in the grid / on screen | 1205 / 1212 | |
| key echoed in the grid / on screen | 1245 / 1276 | |

Etherm before this work, same machine, earlier rebase (splash branch, median of 4). The shell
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

The shell already started after the window; the splash is drawn natively (no `splash.ps1`), and the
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
| **Shell spawned first, on its own thread** (`pty::spawn` returns at once; ConPTY + `CreateProcess` + the splash feed run on `pty-spawn`; `session::Target` queues the wake messages until the window exists) | `CreateProcess` of pwsh (50–110 ms with the EDR) leaves the first-frame path; the shell starts ~100 ms earlier | yes |
| **Renderer prepared on a thread while the window is created** (`Renderer::prepare` = device, shaders, D2D, DirectWrite, embedded fonts, atlas, UI atlas; `Prepared::attach(hwnd)` = swapchain) | window creation (~10 ms) overlaps the device; first present ~266 → ~110 ms together with the rest of this table | yes |
| **Shaders compiled at build time** (`build.rs` calls `D3DCompile` from `d3dcompiler_47.dll` via raw-dylib for both pairs, `vs/ps` and `qvs/qps`; runtime compile only as fallback) | −33 to −37 ms on the critical path (`shaders` phase 33–37 ms → <1 ms) | yes |
| Highlighter regexes compiled on a thread | a few ms off the main thread | yes |
| **Frame pacing from the display mode** (`EnumDisplaySettingsW`) instead of `DwmGetCompositionTimingInfo` | At the time DWM reported 32 Hz while the display mode was faster, so every frame after the first waited up to 31 ms. The prompt reached the screen 15–30 ms after it reached the grid, and that dropped to 7–12 ms. Over Remote Desktop (the final series) both report 32 Hz, so the change makes no difference there | yes |
| **Profile block** (`bench/profile-block.ps1`, at the top of the user profile, between `# >>> etherm-perf` and `# <<< etherm-perf`; backup in `Microsoft.PowerShell_profile.ps1.bak-etherm-perf`) | see below | yes |
| — cached `oh-my-posh init` | `oh-my-posh init pwsh` launches oh-my-posh.exe twice (the init line, and inside its script `print secondary` for the `>>` prompt), 250–400 ms each under the EDR and EcoQoS. The block keeps a copy of the init script with the secondary prompt already written in, keyed by theme and palette, reuses it with a fresh `POSH_SESSION_ID`, and regenerates it on a background runspace after the first prompt (so an oh-my-posh update is picked up by the next session). OMP init ~650–900 → ~120 ms | yes |
| — skip `chcp 65001` | `[Console]::InputEncoding/OutputEncoding` already call `SetConsoleCP/SetConsoleOutputCP`; the block turns that one call into a no-op | yes (a few tens of ms, inside the noise) |
| — `Ctrl+Alt+Shift+F12` redraws the prompt (Etherm only) | used by the spare to refresh its prompt clock | yes |
| **Spare / resident Etherm** (`etherm --resident`, `src/spare.rs`) | see below | yes, opt-in |
| Avoid `Clear-Host` | already done upstream under Etherm (splash agent) | — |
| Instant prompt (cached prompt drawn by Etherm while pwsh loads, keys buffered) | **not built.** ConPTY already buffers keys typed before the prompt, so it would only change what is painted, not when the shell can act; the athanor rprompt has a clock and git state that would be painted stale; and the spare gives the real prompt in less time. | no |
| Static CRT, fewer DLLs, fewer `windows` features | not worth it: process start to `main` is 15–20 ms warm, the same as an empty Rust exe (floor below); the time is in the kernel and the EDR, not in Etherm's imports | no |
| Fewer font fallback lookups, atlas preloading | fonts are now in-memory collections (`embedded()`, 3–5 ms on the renderer thread, overlapping the D3D device). Rasterizing the splash glyphs takes 12–16 ms after the renderer is ready (`draw-start` → `raster`); moving it earlier would need CPU rasterization in parallel with device creation | left on the table |

### The spare (resident) Etherm

`etherm --resident` builds a whole Etherm with its window hidden: renderer, splash, pwsh started and
sitting at its prompt. It listens on a named pipe (`\\.\pipe\etherm-spare-<session>-<user>`, local
clients only, first instance only). A plain `etherm` (no arguments) first tries that pipe; if a
spare answers, the spare shows its window (with `AllowSetForegroundWindow` from the launcher so it
may take the foreground) and the launcher exits. The shown window then launches the next spare.
While hidden, the spare refreshes its splash (clock, bars, card) and its prompt clock once a minute.
`etherm --resident=off` closes it; `ETHERM_NO_SPARE=1` makes a launch ignore it.

Cost of accepting it: one hidden Etherm + one pwsh + one OpenConsole running all the time
(measured: Etherm 156 MB working set / 154 MB private, pwsh 144 / 69 MB, OpenConsole 11 / 2 MB; about **310 MB working set, 225 MB private** in total), one oh-my-posh run per minute while idle, and the new tab's shell carries the
environment from when the spare started (like a shell started before you changed a variable). The
spare is not started automatically: it needs `etherm --resident` once (for example at logon).

Recommendation: **accept it if opening a terminal instantly matters to the user.** It is the only
way to get below the shell's own startup time (1.2 s with this profile). It costs about a quarter of a
gigabyte of a 16 GB machine. It is opt-in and fails safe: with no spare, `etherm` starts normally.
Without it, the normal start is already 1.7x faster than Windows Terminal to a usable prompt and
17x faster to the splash.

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
   (device creation alone is about 40 ms). Etherm's first frame with the whole splash takes 113 ms, 14 ms above that
   floor. Of those 14 ms, 12–16 ms is rasterizing the splash's glyphs. A GDI window paints in 55 ms, so even a GDI
   terminal would reach (a) 610 / 55 = 11x at most.

So 100x needs no `CreateProcess` at all on the hot path. The spare would have to own the
"open a terminal" hotkey itself and show its window in one frame (5–10 ms with the window and the
frame already built). That would give about 2219 / 10 ≈ 200x for (c). This was not built: see below.

## Left on the table

- **Global hotkey in the spare** (the only path to 100x): the spare registers the hotkey with
  `RegisterHotKey`. A press shows the pre-built window, and the next spare is built in the background. Expected: one
  frame, 5–10 ms. Ethereon already has `hotkey.rs`. Etherm has no hotkey yet, and this changes how the user opens
  the terminal, so it is a product decision.
- **Glyph rasterization off the critical path** (12–16 ms of the 113 ms first frame). The splash glyphs could be
  rasterized on the CPU (DirectWrite glyph runs + `glyphs.rs`) while the D3D device is created, and
  uploaded to the atlas when it exists.
- **A GDI or blank first frame before D3D** (the floor is 55 ms instead of 99). It only helps (a), because the
  splash still needs the atlas.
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
- `apps/etherm/bench/profile-marks.ps1`: profile breakdown; `bench/profile-block.ps1`: copy of the profile block.
- `apps/etherm/src/trace.rs`: `ETHERM_STARTUP_TRACE`.
- `apps/etherm/src/spare.rs`: the spare.
