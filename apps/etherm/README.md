# Etherm

A native Windows terminal for PowerShell, Git Bash, WSL and cmd. No WebView: a Win32 window, the shell
in a ConPTY, `alacritty_terminal` for the emulation and a Direct3D 11 renderer of its own, built like
[refterm](https://github.com/cmuratori/refterm). It looks like the user's PowerShell (the athanor config)
and adds output highlighting, links, search, Sixel images and a performance panel.

Status: **phase 1, a prototype to try out** (see "Phase 1 test" below and stage 7 in
[docs/PLAN.md](../../docs/PLAN.md)).

## Usage

```
etherm                  PowerShell 7 (Windows PowerShell if pwsh is not installed)
etherm bash             Git Bash
etherm wsl              WSL, starting in ~
etherm cmd              Command Prompt
etherm powershell       Windows PowerShell 5.1
etherm -- prog args     any other program
etherm --cwd C:\dir     start in that folder (combines with any of the above)
etherm --hud            start with the performance panel on
```

The shell gets `TERM_PROGRAM=Etherm` and `COLORTERM=truecolor`. The PowerShell profile and athanor's
splash check for `Etherm` to pick the athanor theme and show the engraving with Sixel.

## Keys

| Keys | Action |
|---|---|
| Ctrl C | Copy if there is a selection; otherwise it goes to the shell |
| Ctrl Shift C | Copy |
| Ctrl V, Ctrl Shift V, right click | Paste (right click copies if there is a selection, like Windows Terminal) |
| Shift Enter | Alt Enter to the shell: PSReadLine adds a line without running (same as the user's Windows Terminal) |
| Ctrl Shift F | Search. Enter: older match, Shift Enter: newer, Esc: close |
| Ctrl Shift T, "+ New tab" | New tab with the same shell, in the current tab's folder (OSC 7 / OSC 9;9) |
| Ctrl Shift W, middle click on a tab, its × | Close the tab (the last one closes the window) |
| Ctrl Tab / Ctrl Shift Tab | Next / previous tab |
| Ctrl 1 ... Ctrl 8, Ctrl 9 | Go to that tab; Ctrl 9 goes to the last one |
| Menu button (≡) | New tab, a tab with another shell (PowerShell, Windows PowerShell, Git Bash, WSL, cmd), new window |
| Ctrl Shift N | New window in the same folder (OSC 7 / OSC 9;9) |
| Ctrl + / Ctrl - / Ctrl 0, Ctrl wheel | Font size |
| Shift PgUp / PgDn, Ctrl Shift Up / Down / Home / End | Scroll the history |
| Ctrl Shift H | Output highlighting on or off |
| Ctrl Shift F12 | Performance panel (fps, ms per frame, MB/s in, glyphs, grid, cell size) |
| Ctrl click | Open the link under the mouse (it is underlined on hover) |
| Double / triple click | Select a word / a line; Shift click extends |

## Style

Read from `~/.config/athanor` (`theme`, `palette`, `palettes.json`), the files `theme` writes. With the
athanor theme: the palette's colors, PxPlus IBM VGA 8x16 with Hack Nerd Font Mono for icons, no
antialiasing, block cursor, 8 px padding, 164x46 cells. With illusi0n or without those files: Dark+ and
Hack Nerd Font Mono. Etherm checks those files every 250 ms and reloads like Windows Terminal does.

## Window and tabs

No Windows frame: Etherm draws Ethereon's title bar (`Titlebar.svelte`, with the sizes of the theme in
the reference screenshot): menu button, tabs (terminal icon, folder name, ×, the active one boxed with a
border), "+ New tab" and minimize / maximize / close; below, the terminal inside a panel with a 1 px
border and rounded corners (`TermPane.svelte`). The bar uses JetBrains Mono Bold (embedded in the exe as
woff2, OFL) and lucide's icons drawn with the same strokes. Colors come from the palette (background
and text) with the proportions Ethereon's theme has, so palette changes apply to the bar too. Sizes are
CSS pixels scaled by the monitor's DPI.

Each tab is its own shell with its own grid, history, selection and search; tabs in the background keep
reading. A tab is named after its shell's folder: the first folder the shell reports right away, later
ones after the shell stays there 15 s (Ethereon's default, so passing through folders doesn't flicker).
When a shell exits with 0 its tab closes; with another code the tab says so until Enter or Esc. With
many tabs they shrink evenly; narrow ones show the × only on the active or hovered tab, very narrow ones
only the icon.

Windows still moves, snaps, resizes and maximizes the window: `WM_NCHITTEST` reports the bar as the
caption (drag, double click maximizes), the edges for resizing and the maximize button as
`HTMAXBUTTON`, so Windows 11 shows the snap layouts there. Maximized, the client area is inset by the
frame Windows pushes off screen.

`ETHERM_TEST=1` (automatic tests): the window opens without activating and at the bottom of the z-order;
mouse leave tracking is off there, so hover can be tested with posted `WM_MOUSEMOVE` messages.

## How it works

| File | What it does |
|---|---|
| `main.rs` | Window (frameless, hit-testing), message loop, tabs, keyboard, mouse, selection, search, zoom, timers |
| `chrome.rs` | Title bar, tabs and the terminal panel: layout, colors, drawing (as quads) and what is under the mouse |
| `session.rs` | One tab: its shell, emulation, view state and folder name |
| `pty.rs` | Shell resolution, ConPTY, reader / writer / exit threads |
| `emu.rs` | `alacritty_terminal` plus what it does not do: Sixel (as private-use cells in the grid), OSC 7 / 9;9, DA1 |
| `sixel.rs` | Sixel decoder |
| `view.rs` | Grid -> GPU cells: colors, glyphs, selection, cursor, highlighting, search matches, panels |
| `render.rs` | Direct3D 11 + DirectWrite: glyph atlas, one pixel shader for the whole window, and a second pass of rounded rectangles plus an atlas of the bar's texts and icons |
| `highlight.rs` | Output highlighting rules (same as Ethereon's `highlight.ts`) |
| `input.rs` | Keys and mouse -> VT sequences |
| `config.rs` | The athanor style |
| `splash.rs` | athanor's splash, native: a port of `~/.config/athanor/splash.ps1` (Windows Terminal branch) that produces the same VT bytes |
| `sysinfo.rs` | The splash's system data with direct Win32 calls (registry, memory, disk, uptime, the shell's file version) |

With PowerShell and the athanor theme, Etherm builds the splash on a thread while the window is created
(about 3 ms in a debug build: 1 ms of system data, 1 ms of files, 0.5 ms to render), feeds it into the
grid before starting the shell and leaves the cursor below the engraving; ConPTY inherits that position
(`PSEUDOCONSOLE_INHERIT_CURSOR`, which `portable-pty` already passes). The profile skips its own
`Clear-Host` and greeting under `TERM_PROGRAM=Etherm`; `theme` still redraws it with `splash.ps1`. Both
share `splash-seen.txt`, so the engravings keep cycling as a playlist. If PowerShell would start in
`$HOME`, it starts in `~\Desktop` (what the profile's `cd desktop` does).

Each distinct glyph is drawn once with Direct2D into an atlas texture. Each frame uploads the grid as an
array of 16-byte cells and a single full-screen pixel shader paints everything, so a frame costs the same
whatever is on screen (0.3 ms on the user's PC). The reader thread parses at full speed; the window draws
at most once per monitor refresh while output streams (a high-resolution waitable timer), and a lone
keystroke echo is drawn immediately.

`build.rs` embeds the icon and manifest and copies Windows Terminal's ConPTY (`conpty.dll`,
`OpenConsole.exe`, from `apps/desktop/src-tauri/conpty`) next to the exe: Windows' own ConPTY drops Sixel.

## Debugging

`ETHERM_TRACE=file` saves everything the shell sends, byte for byte.

`ETHERM_TEST=1` is for automated tests: the window appears without being activated, at the bottom of the
z-order, and errors go to stderr instead of a dialog, so it never takes focus or covers anything. Capture
it with `PrintWindow(hwnd, PW_RENDERFULLCONTENT)`, which works for covered windows.

## Numbers (December 2026, release, 164x46, `cmd /c type` of a 16.5 MB file from pwsh -NoProfile)

| | Time | Memory (working set) |
|---|---|---|
| Etherm | 10.2 s | 93 MB |
| Windows Terminal 1.25 | 11.5 s | 129 MB |

Both are capped by ConPTY (see the terminal-perf notes): the renderer is not the bottleneck for local
shells. Etherm draws at the monitor's refresh rate (180 fps here) at 0.3 ms per frame.

## Phase 1 test

What to try before deciding whether to continue:

1. Open it from the Start menu (`Etherm`) or Win+R `etherm`, use it a day as the main PowerShell.
2. Typing feel (latency) compared with Windows Terminal.
3. The splash, the prompt, `theme umber` and back (Etherm should reload by itself).
4. Selection, copy/paste, right click, Ctrl click on a link, Ctrl Shift F search, zoom.
5. `etherm bash`, `etherm wsl` with `vim` / `htop` (mouse, alternate screen, resizing).
6. Anything that looks different from Windows Terminal.

Known gaps (phase 2): splits, dragging tabs to reorder them, the agent's terminals from Ethereon (SSH hosts from the vault),
IME composition window position, accessibility (UI Automation), underline color, the splash image breaks
into stripes when narrowing the window (text reflow), shell-integration marks (OSC 133). Inherited from
Windows Terminal's ConPTY (needed for Sixel): Python 3.12's REPL overwrites a line at the bottom row,
the same as in Windows Terminal and Ethereon.
