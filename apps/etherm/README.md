# Etherm

A native Windows terminal for PowerShell, Git Bash, WSL and cmd. No WebView: a Win32 window, the shell
in a ConPTY, `alacritty_terminal` for the emulation and a Direct3D 11 renderer of its own, built like
[refterm](https://github.com/cmuratori/refterm). It looks like Ethereon's terminal (its Neovim theme, see
"Style") and adds output highlighting, links, search, Sixel images and a performance panel.

Status: **phase 3, to try out** (see "Test" below and stage 7 in
[docs/PLAN.md](../../docs/PLAN.md)).

## Install

Two downloads, both on the [Releases](https://github.com/MartinSchubert04/Ethereon/releases) page:

- **With Ethereon:** `Ethereon-X.Y.Z-setup.exe` (tags `vX.Y.Z`) installs `etherm.exe` next to
  `ethereon.exe` (`%LOCALAPPDATA%\Ethereon`), beside the ConPTY Ethereon already ships, and updates
  with Ethereon. Ethereon opens it from there; it has no Start menu shortcut or Win+R entry of its own.
- **Etherm alone:** `Etherm-X.Y.Z-setup.exe` (tags `etherm-vX.Y.Z`, a release that is never marked
  as the latest) installs for the current user, without admin, into `%LOCALAPPDATA%\Programs\Etherm`:
  `etherm.exe`, `conpty.dll`, `OpenConsole.exe`, a Start menu shortcut `Etherm`, an App Paths entry
  (Win+R `etherm`) and an uninstaller in Settings > Apps. English or Spanish, following Windows. `/S`
  installs silently and `/D=<folder>` (last) picks another folder. It installs over a copy put there
  by hand. There is no updater: run the new installer over the old one.
  `Etherm-X.Y.Z-portable.zip` has the same three files plus the ConPTY license; keep them together.

What both installers do with an Etherm that is running from the folder they update
(`installer/etherm-common.nsh`, used by `installer/etherm.nsi` and by Ethereon's
`apps/desktop/src-tauri/nsis/hooks.nsh`):

- Open windows keep running: Windows lets a running exe or a loaded DLL be renamed, so the files in
  use become `<file>.<n>.old`, the new ones are written, and the next install or the uninstall deletes
  the `.old` files nobody uses anymore. New windows get the new version.
- If autostart (`--autostart=on`) points to that folder, the resident Etherm is closed with
  `--resident=off` before copying and started again from the new exe afterwards. A resident Etherm
  from another folder is left alone (there is one per user).
- Uninstalling removes the autostart value if it points to that folder, closes the Etherm windows
  and their OpenConsole running from it (asking first, unless silent), and removes the Start menu
  shortcut and the App Paths entry only if they point to it.

Releasing Etherm alone: bump `version` in `apps/etherm/Cargo.toml` (and its entry in `Cargo.lock`),
commit, then `git tag etherm-vX.Y.Z` and push the tag. `.github/workflows/etherm.yml` runs the tests,
checks that the tag matches `Cargo.toml`, builds and publishes both files.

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
etherm --resident       keep a hidden, ready Etherm: the next `etherm` opens in ~22 ms, the hotkey in ~4 ms (~310 MB)
etherm --resident=off   close it
etherm --autostart=on   start `etherm --resident` at logon (HKCU Run value "Etherm"); =off removes it
```

### Hotkey

The resident Etherm registers a global hotkey, **Ctrl+Alt+T** by default (Ethereon uses
Ctrl+Shift+Alt+T). A press shows the hidden window in one frame, already with the splash and the
prompt, and the next hidden Etherm starts building in the background. After a press, the window
that was shown keeps the hotkey until the new hidden one is ready and takes it over; a press in
between opens a normal `etherm`. So every press opens a new window, like `wt -w new`.

To change it, write the combination on the first line of `%USERPROFILE%\.config\etherm\hotkey`
(lines starting with `#` are ignored), or set `ETHERM_HOTKEY`, then restart the resident one
(`etherm --resident=off`, `etherm --resident`). Examples: `Ctrl+Alt+T`, ``Win+` ``, `Ctrl+Shift+F12`,
`F13`. `off` turns it off. Modifiers: Ctrl, Alt, Shift, Win. Keys: letters, digits, F1–F24, `` ` ``,
Space, Enter, Tab, Esc and the other named keys in `src/hotkey.rs`. A key without a modifier is only
accepted for F keys. If another program already holds the combination, the resident Etherm keeps
retrying and shows one message saying which file to change.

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
| Drag a tab | Move it to another place in the bar |
| Ctrl 1 ... Ctrl 8, Ctrl 9 | Go to that tab; Ctrl 9 goes to the last one |
| Menu button (≡) | New tab, a tab with another shell (PowerShell, Windows PowerShell, Git Bash, WSL, cmd), new window |
| Ctrl Shift N | New window in the same folder (OSC 7 / OSC 9;9) |
| Ctrl + / Ctrl - / Ctrl 0, Ctrl wheel | Font size |
| Shift PgUp / PgDn, Ctrl Shift Up / Down / Home / End | Scroll the history |
| Ctrl Up / Ctrl Down | Previous / next prompt (shell-integration marks; without marks, or in vim / htop, the keys go to the shell) |
| Click on a prompt's mark (left margin) | Select that command's output |
| Ctrl Shift H | Output highlighting on or off |
| Ctrl Shift F12 | Performance panel (fps, ms per frame, MB/s in, glyphs, grid, cell size) |
| Ctrl click | Open the link under the mouse (it is underlined on hover) |
| Double / triple click | Select a word / a line; Shift click extends |

## Style

Read from `~/.config/athanor` (`theme`, `palette`, `palettes.json`), the files `theme` writes. Etherm
checks those files every 250 ms and reloads like Windows Terminal does.

- **athanor theme (default)**: the terminal looks like Ethereon's with its Neovim theme
  (`[data-theme="neovim"]` in `apps/desktop/src/styles/themes.css`, xterm.js options in
  `TermPane.svelte`): background `#0c0c0c`, text `#d4d4d4`, cursor `#d0d0d0`, its 16 ANSI colors,
  block cursor, JetBrains Mono at 14 CSS px (scaled by the monitor's DPI) with Symbols Nerd Font Mono
  for icons (only in Ethereon's unicode-range), then Consolas and Windows' fallback (❯ comes from
  Segoe UI Symbol, as in Ethereon). 185x44 cells, the grid of the reference screenshot. The athanor
  palette still drives what the shell prints in truecolor (splash, oh-my-posh, PSReadLine).
  `ETHERM_STYLE=athanor` brings back the previous look: the palette's colors, PxPlus IBM VGA 8x16
  with Hack Nerd Font Mono, no antialiasing, 164x46 cells.
- **illusi0n theme, or no athanor files**: Dark+ and Hack Nerd Font Mono.

The fonts are embedded in the exe (JetBrains Mono latin and latin-ext, regular and bold, as woff2 from
`@fontsource/jetbrains-mono`, OFL; Symbols Nerd Font Mono from `apps/desktop/src/fonts`, MIT), so
nothing has to be installed. Loading them costs about 3.5 ms (once per renderer: 2 ms unpacking the
four woff2, 1 ms building the collections; Symbols Nerd Font Mono is read in place, not copied).

What makes it look like xterm.js in Chromium rather than like a native terminal:

- **Cell size** as xterm measures it: width = floor(advance x px), height = ceil((round(ascent) +
  round(descent)) in CSS px x scale), baseline one (rounded) descent above the cell's bottom. JetBrains
  Mono at 14 px and 125 % gives 10x23.
- **Text**: ClearType coverage (white on opaque black, gamma 1, no contrast) averaged over the three
  channels, then Skia's mask gamma for the text color (`SkMaskGamma`: 3-bit luminance, gamma 2.3,
  contrast 1.5, fitted against the screenshot). Grayscale, like canvas text on a transparent
  atlas.
- **Box drawing and block elements** (U+2500-259F and the U+1FB70-1FB97 eighth blocks xterm defines) are
  drawn by `glyphs.rs` with xterm's own definitions (`customGlyphs`): eighths of the cell, lines of
  1 CSS px (3 for heavy) centered on half pixels, the shades as xterm's 4x4 patterns, partial
  coverage where an edge falls inside a pixel, and corners with the quarter-pixel rows Skia's path
  rasterizer leaves.
- **Sixel images** are stretched to the cell size with bilinear filtering, like the image addon.

`ETHERM_DPI=120` (only with `ETHERM_TEST=1`) forces the scale, to compare captures with ones taken on
another monitor.

## Shell integration and underlines

The shell marks its prompts with OSC 133 (`A` prompt start, `B` prompt end, `C` command start,
`D;code` command end), as Windows Terminal, VS Code, WezTerm and Ghostty read them. oh-my-posh sends
them with `"shell_integration": true` in the theme (set in `athanor.omp.json` and `illusi0n.omp.json`;
Windows Terminal reads them too and Ethereon ignores them, so nothing changes there). Etherm shows:

- a thin line in the left margin at each prompt: gray while there is no result (the current prompt,
  a running command, an empty line), green when the command ended with 0, red otherwise. The colors
  are the palette's (`dim`, ANSI green, ANSI red; `Palette::mark` in `config.rs`);
- the same marks on the scrollbar while it is visible;
- Ctrl Up / Ctrl Down to jump between prompts, and a click on a mark to select its command's output.

The mark lives in the grid, like the Sixel cells: a private zero-width character on the first cell
the prompt writes, so it scrolls, reflows and clears (`Clear-Host`) with the text. Copying leaves it out.

Underlines: SGR 4 and 4:1 to 4:5 (single, double, curly, dotted, dashed), in their own color with
SGR 58 (`58;5;n`, `58;2;r;g;b`, also with colons) and back to the text color with SGR 59.
## Window and tabs

No Windows frame: Etherm draws Ethereon's title bar (`Titlebar.svelte`, with the sizes of the theme in
the reference screenshot): menu button, tabs (terminal icon, folder name, ×, the active one boxed with a
border), "+ New tab" and minimize / maximize / close; below, the terminal inside a panel with a 1 px
border and rounded corners (`TermPane.svelte`). The bar uses JetBrains Mono Bold (embedded in the exe as
woff2, OFL) and lucide's icons drawn with the same strokes. Colors come from the palette (background
and text) with the proportions Ethereon's theme has, so palette changes apply to the bar too. Sizes are
CSS pixels scaled by the monitor's DPI.

Each tab is its own shell with its own grid, history, selection and search; tabs in the background keep
reading. Tabs can be dragged to reorder them: a tab takes its neighbor's place once the mouse crosses
the middle of that neighbor.

A tab is named after its shell's folder: the first folder the shell reports right away, later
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
| `emu.rs` | `alacritty_terminal` plus what it does not do: Sixel (as private-use cells in the grid), OSC 7 / 9;9, OSC 133 marks, DA1 |
| `marks.rs` | Prompt marks in the window: margin lines, scrollbar marks, jump to prompt, select a command's output |
| `tabdrag.rs` | Dragging tabs to reorder them |
| `sixel.rs` | Sixel decoder |
| `view.rs` | Grid -> GPU cells: colors, glyphs, selection, cursor, highlighting, search matches, panels |
| `glyphs.rs` | Box drawing, block elements and shades drawn by hand, with xterm's definitions |
| `render.rs` | Direct3D 11 + DirectWrite: embedded fonts, glyph atlas, one pixel shader for the whole window, and a second pass of rounded rectangles plus an atlas of the bar's texts and icons |
| `highlight.rs` | Output highlighting rules (same as Ethereon's `highlight.ts`) |
| `input.rs` | Keys and mouse -> VT sequences |
| `config.rs` | The style (Ethereon's Neovim terminal, the old athanor look, Dark+) |
| `splash.rs` | athanor's splash, native: a port of `~/.config/athanor/splash.ps1` (Windows Terminal branch) that produces the same VT bytes |
| `sysinfo.rs` | The splash's system data with direct Win32 calls (registry, memory, disk, uptime, the shell's file version) |

With PowerShell and the athanor theme, Etherm builds the splash on a thread while the window is created
(about 3 ms in a debug build: 1 ms of system data, 1 ms of files, 0.5 ms to render), feeds it into the
grid before starting the shell and leaves the cursor below the engraving; ConPTY inherits that position
(`PSEUDOCONSOLE_INHERIT_CURSOR`, which `portable-pty` already passes). The profile skips its own
`Clear-Host` and greeting under `TERM_PROGRAM=Etherm`; `theme` still redraws it with `splash.ps1`. Both
share `splash-seen.txt`, so the engravings keep cycling as a playlist (a resident Etherm keeps the engraving it
picked when it redraws the splash every minute). If PowerShell would start in
`$HOME`, it starts in `~\Desktop` (what the profile's `cd desktop` does).

Each distinct glyph is drawn once with Direct2D into an atlas texture. Each frame uploads the grid as an
array of 20-byte cells and a single full-screen pixel shader paints everything, so a frame costs the same
whatever is on screen (0.3 ms on the user's PC). The reader thread parses at full speed; the window draws
at most once per monitor refresh while output streams (a high-resolution waitable timer), and a lone
keystroke echo is drawn immediately.

`build.rs` embeds the icon and manifest and copies Windows Terminal's ConPTY (`conpty.dll`,
`OpenConsole.exe`, from `apps/desktop/src-tauri/conpty`) next to the exe: Windows' own ConPTY drops Sixel.

## Debugging

`ETHERM_TRACE=file` saves everything the shell sends, byte for byte.

`ETHERM_TEST=1` is for automated tests: the window appears without being activated, at the bottom of the
z-order, and errors go to stderr instead of a dialog, so it never takes focus or covers anything. It also leaves
the engraving playlist (`splash-seen.txt`) alone, in Etherm and in `splash.ps1`. Capture
it with `PrintWindow(hwnd, PW_RENDERFULLCONTENT)`, which works for covered windows.

## Startup (December 2026, release, medians)

On the user's desktop (i5-12600KF, RTX 5070, 143 Hz, the real profile), from `CreateProcess` or
from the hotkey message:

| | First frame | Splash on screen | Prompt on screen | Prompt + key echoed |
|---|---|---|---|---|
| Windows Terminal + pwsh (lower bounds) | 438 ms | 1231 ms | 1436 ms | 1456 ms |
| Etherm | 58 ms | 58 ms | 692 ms | 725 ms |
| Etherm, `etherm` with `--resident` waiting | 22 ms | 22 ms | 22 ms | 39 ms |
| Etherm, hotkey with `--resident` waiting | 3.4 ms | 3.6 ms | 3.6 ms | 14 ms |

Method, floors and the 100x verdict (reached with the hotkey: 129x, 342x, 399x and 105x for the key echo, which is mostly pwsh's own time): [docs/etherm-perf.md](../../docs/etherm-perf.md).
`ETHERM_STARTUP_TRACE=file` writes a timestamp per startup phase. `ETHERM_WARP=1` draws with WARP (software Direct3D)
all the time and `ETHERM_WARP=0` uses the GPU from the first frame; by default a normal start draws
its first frames with WARP (its device is ready in ~44 ms, the NVIDIA one in ~190) and switches to the GPU
when that is ready.

## Throughput (December 2026, release, 164x46, `cmd /c type` of a 16.5 MB file from pwsh -NoProfile)

| | Time | Memory (working set) |
|---|---|---|
| Etherm | 10.2 s | 93 MB |
| Windows Terminal 1.25 | 11.5 s | 129 MB |

Both are capped by ConPTY (see the terminal-perf notes): the renderer is not the bottleneck for local
shells. Etherm draws at the monitor's refresh rate (180 fps here) at 0.3 ms per frame.

## Test

What to try before deciding whether to continue:

1. Open it from the Start menu (`Etherm`) or Win+R `etherm`, use it a day as the main PowerShell.
2. Typing feel (latency) compared with Windows Terminal.
3. The splash, the prompt, `theme umber` and back (Etherm should reload by itself).
4. Selection, copy/paste, right click, Ctrl click on a link, Ctrl Shift F search, zoom.
5. `etherm bash`, `etherm wsl` with `vim` / `htop` (mouse, alternate screen, resizing).
6. `etherm --resident`, then Ctrl+Alt+T from anywhere (a new window each time); Ctrl+Up / Ctrl+Down between prompts.
7. Anything that looks different from Windows Terminal.

Known gaps: splits, the agent's terminals from Ethereon (SSH hosts from the vault),
IME composition window position, accessibility (UI Automation), the splash image breaks into stripes
when narrowing the window (text reflow), SGR 21 (double underline in xterm; `alacritty_terminal` ignores
it), the shell-integration marks need the shell to send OSC 133 (oh-my-posh does; plain cmd and bash
without a prompt hook don't). Inherited from
Windows Terminal's ConPTY (needed for Sixel): Python 3.12's REPL overwrites a line at the bottom row,
the same as in Windows Terminal and Ethereon.
