# Etherm phase 3 plan (temporary)

This file is deleted when phase 3 ends; what remains goes to `docs/PLAN.md`, the README and
`docs/etherm-perf.md`.

Goal (the user's words): Etherm looks practically the same as the reference PowerShell screenshot,
takes what is worth taking from modern terminals, and opens and shows everything **100x faster than
PowerShell**, or proves why it can't.

Phase 2 (tag `etherm-v0.2.0`, measured on the work notebook over Remote Desktop, on battery, with an
EDR): 58x to the splash with the spare, 1.7x to the prompt without it. The only path past 100x it
found: a global hotkey answered by an Etherm that is already running.

## Phase 3 work

| # | What | Branch | Owner | Status |
|---|---|---|---|---|
| 1 | This machine: profile and `splash.ps1` recognize `TERM_PROGRAM=Etherm` (no Clear-Host or greeting, athanor theme, Sixel engraving); backups `*.bak-etherm` | `etherm-perf2` | perf agent | done (profile + splash.ps1 edited; cached oh-my-posh init under Etherm; copy in apps/etherm/bench/profile-etherm.ps1) |
| 2 | Global hotkey answered by the spare: shows the pre-built window in one frame, builds the next spare | `etherm-perf2` | perf agent | done (`src/hotkey.rs`, Ctrl+Alt+T by default, `~/.config/etherm/hotkey` or `ETHERM_HOTKEY`; `etherm --autostart=on\|off`, not enabled here) |
| 3 | Measure on this desktop (local console, AC, no RDP): baseline WT + pwsh, Etherm, spare, hotkey; floors; second-machine section in `docs/etherm-perf.md` with the 100x verdict | `etherm-perf2` | perf agent | done (second-machine section in `docs/etherm-perf.md`; WARP first frame; faster key echo) |
| 4 | Splash bugs: `[Math]::Min(1, $x)` int overload in `splash.ps1` and `splash.rs`; test runs must not advance the engraving playlist | `etherm-modern` | modern agent | done: both use `1.0`/`-1.0` (December days last ~14 h); `ETHERM_TEST=1` leaves `splash-seen.txt` alone in Etherm and `splash.ps1`; a resident Etherm keeps its engraving on the minute refresh |
| 5 | Modern-terminal improvements: shell-integration marks (OSC 133) with jump to previous / next prompt and marks by the scrollbar; underline styles and colors (SGR 4:x, 58/59) | `etherm-modern` | modern agent | done: OSC 133 marks (margin line gray/green/red, scrollbar marks, Ctrl Up/Down, click selects the output; oh-my-posh `shell_integration` on in both themes); underline color (styles were already drawn); also tab reordering by drag |
| 6 | Merge both into `etherm`, `cargo test -p etherm` without warnings, screenshot vs the reference, tag | `etherm` | coordinator | todo |
