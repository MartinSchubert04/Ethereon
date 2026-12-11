# Etherm startup speed

Goal (workstream C of `docs/ETHERM-PLAN.md`): Etherm should open and show everything 100x faster
than PowerShell. "Everything" means the window is up, the athanor splash is drawn (engraving,
sigil, clock, sheet, bars, card) and the prompt is ready to take a keystroke. This document has the
method, the numbers, what was tried, the floors of this machine, and the verdict.

Measured on branch `etherm-perf` rebased on `origin/etherm` at **4c1980b** (the merged terminal look).

## Verdict

@@VERDICT@@

## Machine and conditions

| | |
|---|---|
| CPU / RAM / disk | Intel i7-13700H (20 threads), 16 GB, SK Hynix NVMe SSD, Intel UHD graphics |
| OS | Windows 11 Pro 10.0.26300, two monitors, primary at 180 Hz |
| Power | **On battery** (Balanced plan). Battery clocks are lower and Windows applies EcoQoS more aggressively; numbers on AC would be lower for every row |
| Security | An EDR agent hooks every process creation (adds tens of ms to each `CreateProcess`, more for a new exe) |
| Load | Other agents were compiling in parallel. The bench records CPU busy % in the 500 ms before each run (`busy`); runs are interleaved so the noise falls evenly on every variant |
| Software | Windows Terminal 1.25.3131.0, pwsh 7.7.1 (MSIX), oh-my-posh 29.31.1 (MSIX), PSReadLine 2.4.5, Terminal-Icons 0.11.0 |
| Windows | **Never in the foreground.** Test windows must not take focus or cover the user's work: Etherm runs with `ETHERM_TEST=1` (shown with `SW_SHOWNOACTIVATE` at the bottom of the z-order), Windows Terminal and conhost are launched with `SW_SHOWMINNOACTIVE`. No foreground run was done (decided by the coordinator) |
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

@@RESULTS@@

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
| **Frame pacing from the display mode** (`EnumDisplaySettingsW`) instead of `DwmGetCompositionTimingInfo` | On battery DWM reported ~32 Hz (dynamic refresh rate idling down), so every frame after the first waited up to 31 ms: the prompt reached the screen 15–30 ms after it reached the grid. Now one 180 Hz interval | yes |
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
(@@SPARE_MEM@@), one oh-my-posh run per minute while idle, and the new tab's shell carries the
environment from when the spare started (like a shell started before you changed a variable). The
spare is not started automatically: it needs `etherm --resident` once (for example at logon).

Recommendation: @@SPARE_REC@@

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

@@SHELL_FLOORS@@

## Proof: why 100x is not reachable here

@@PROOF@@

## Left on the table

@@LEFT@@

## Files

- `apps/etherm/examples/startbench.rs`: the bench (no focus stealing, console polling, trace marks).
- `apps/etherm/examples/floor.rs`: the floors.
- `apps/etherm/bench/series.ps1`, `bench/analyze.py`: the final interleaved series and its tables.
- `apps/etherm/bench/profile-marks.ps1`: profile breakdown; `bench/profile-block.ps1`: copy of the profile block.
- `apps/etherm/src/trace.rs`: `ETHERM_STARTUP_TRACE`.
- `apps/etherm/src/spare.rs`: the spare.
