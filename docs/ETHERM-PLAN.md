# Etherm, phase 2: working plan (self-destructs)

**This file is deleted in the commit that closes the work.** What survives goes to `docs/PLAN.md`
(decisions, pending) and `apps/etherm/README.md` (usage, numbers).

## Goal

Etherm (renamed from Ether) opens and looks practically the same as the user's PowerShell inside
Ethereon with the athanor theme (screenshot of 10 Dec 2026): Ethereon-style title bar with tabs, the
bordered panel, the splash (engraving, host sigil, pixel clock, date, planetary hour, moon, MUD room,
character sheet, four bars, card of the day) and the oh-my-posh prompt with the time on the right.
Commands and the rest of the look come later.

And it opens **100x faster than PowerShell** to the splash and prompt fully drawn. If that can't be
done, the reason is measured and written down, not assumed.

## Workstreams (in parallel, one branch and worktree each, merged into `etherm`)

| # | Branch | What | Owns |
|---|---|---|---|
| A | `etherm-splash` | Native splash: Rust port of `~/.config/athanor/splash.ps1` that produces the same VT bytes (same rows, columns, colors, image) and feeds them to the emulator before the shell exists. System data with direct Win32 calls (registry, `GlobalMemoryStatusEx`, `GetDiskFreeSpaceExW`, `GetTickCount64`, file version of `pwsh.exe`). The PowerShell profile skips its own splash and `Clear-Host` under `TERM_PROGRAM=Etherm`; the shell starts below the splash (ConPTY `INHERIT_CURSOR`) | `splash.rs`, `sysinfo.rs`, the profile |
| B | `etherm-chrome` | Ethereon's window chrome with the athanor theme: frameless window, title bar with menu button, tabs (icon, name, close, active state), "+ New tab", minimize / maximize / close; the 1 px bordered rounded panel around the grid. Real tabs: one shell per tab, Ctrl Shift T / Ctrl Shift W / Ctrl Tab | `chrome.rs`, `session.rs`, the window parts of `main.rs` |
| C | `etherm-perf` | One agent, only speed. Baseline (pwsh + profile + splash to prompt, in Windows Terminal and in Ethereon) vs Etherm cold and warm. Startup breakdown and cuts: precompiled shaders, no work before the first frame that isn't needed, shell spawned in parallel with the window, instant prompt (drawn by Etherm from a cache while pwsh loads, keys buffered), warm shell for new tabs. Writes the proof with numbers if 100x isn't reachable | startup path, `pty.rs`, `render.rs` init, `docs/etherm-perf.md` |

## Order

1. Rename to Etherm, rebase on `main`, this plan. Done.
2. A, B and C in parallel. Each commits and pushes its branch often.
3. Merge A, then B, then C into `etherm` (C rebases on what is there and re-measures).
4. Screenshot Etherm next to the reference; fix differences.
5. Final numbers in the README, decisions in `docs/PLAN.md`, delete this file, version and push.

## Status

| Step | State |
|---|---|
| 1 | Done |
| A | Done, merged (splash.rs, sysinfo.rs; ~3 ms debug). Note: splash.ps1 has a `[Math]::Min(1, $x)` integer-overload bug that makes every day 12 h; copied on purpose so both agree |
| B | Done, merged (chrome.rs, session.rs, second D3D pass for the bar). The reference is Ethereon's **neovim** theme, not athanor |
| D | Done, merged (`etherm-look`): Neovim terminal style, JetBrains Mono + Symbols Nerd embedded, xterm-like cell metrics (10x23 at 120 DPI), procedural box/block glyphs (`glyphs.rs`), Chromium-like text gamma. Crops vs reference RMS ~0.2-1.4; engraving ~18 |
| C | Running |
