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
`apps/ethereon/src-tauri/nsis/hooks.nsh`):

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
etherm --settings       a window with only the settings open (Sample on); closing settings closes it (Ethereon opens the same screen in a tab: `open` with `settings`)
etherm --resident       keep a hidden, ready Etherm: the next `etherm` opens in ~22 ms, the hotkey in ~4 ms (~310 MB)
etherm --resident=off   close it
etherm --autostart=on   start `etherm --resident` at logon (HKCU Run value "Etherm"); =off removes it
etherm --embed <hwnd>   host Etherm panes inside Ethereon's windows (see "Embedded in Ethereon")
etherm --export-config [file]   the settings as JSON (see "Settings as JSON"), to the file or the output
etherm --import-config <file>   replace the settings with a JSON file's (open windows pick it up)
```

The `--settings` window reopens where and at the size it was left (maximized too), at least
640×420 px CSS. It's kept in `%LOCALAPPDATA%\Etherm\settings-window.txt` (`<ETHERM_CONFIG_DIR>` when
set), not in `etherm.toml`. If that place is no longer on any monitor, it opens at the default size.

### Hotkey

The resident Etherm registers a global hotkey, **Ctrl+Alt+T** by default (Ethereon uses
Ctrl+Shift+Alt+T). A press shows the hidden window in one frame, already with the cover and the
prompt, and the next hidden Etherm starts building in the background. After a press, the window
that was shown keeps the hotkey until the new hidden one is ready and takes it over; a press in
between opens a normal `etherm`. So every press opens a new window, like `wt -w new`.

To change it, use Settings → Startup & hotkey (press Enter on "Global hotkey" and type the
combination; `[hotkey] combo` in `etherm.toml`), or set `ETHERM_HOTKEY`. The resident Etherm
re-registers it right away. The old `~/.config/etherm/hotkey` file is still read when `combo` is not
set. Examples: `Ctrl+Alt+T`, ``Win+` ``, `Ctrl+Shift+F12`,
`F13`. `off` turns it off. Modifiers: Ctrl, Alt, Shift, Win. Keys: letters, digits, F1–F24, `` ` ``,
Space, Enter, Tab, Esc and the other named keys in `src/hotkey.rs`. A key without a modifier is only
accepted for F keys. If another program already holds the combination, the resident Etherm keeps
retrying and shows one message pointing to Settings.

**Dropdown** (`[hotkey] mode = "toggle"`, "Hotkey opens: Dropdown"): the hotkey shows the resident
window at the top of the monitor under the mouse, as wide as the work area and `toggle_height` of its
height (0.45 by default), and hides it again; it also hides when it loses focus. "Start with Windows"
(`autostart`) writes the same HKCU Run value as `--autostart=on`.

The shell gets `TERM_PROGRAM=Etherm` and `COLORTERM=truecolor`. The PowerShell profile and athanor's
cover check for `Etherm` to pick the athanor theme and show the engraving with Sixel.

## Keys

| Keys | Action |
|---|---|
| Ctrl C | Copy if there is a selection; otherwise it goes to the shell |
| Ctrl Shift C | Copy |
| Ctrl V, Ctrl Shift V, right click | Paste (right click copies if there is a selection, like Windows Terminal) |
| Shift Enter | Alt Enter to the shell: PSReadLine adds a line without running (same as the user's Windows Terminal) |
| Ctrl Shift F | Search. Enter: older match, Shift Enter: newer, Alt R: regex on/off, Alt C: case (smart, sensitive, insensitive), Esc: close |
| Ctrl Shift Space | Hints: labels on URLs, paths, IPs, MACs, interfaces, UUIDs, hashes and numbers on screen. Type a label to copy it (Shift: paste it into the shell, Alt: open it), Esc closes |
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
| Ctrl Shift H | Output highlighting on or off (on, even with `[highlight] enabled = false`) |
| Ctrl Shift F12 | Performance panel (fps, ms per frame, MB/s in, glyphs, grid, cell size) |
| Ctrl click | Open the link under the mouse (it is underlined on hover) |
| Double / triple click | Select a word / a line; Shift click extends |
| Ctrl , | Settings (also in the ≡ menu) |
| Ctrl Shift S | Settings over the tab you're on, live: the drawer opens in "This tab" on every page, Cover included (no Sample, no cover preview, no Replay), so each change shows on the real terminal. Ctrl Shift S again, Esc or × closes it; changes are saved as usual. Does nothing in a settings-only window or tab. Ctrl S (no Shift) still goes to the shell: without the kitty or win32-input keyboard protocols the shell can't tell the two apart anyway |
| Ctrl Shift P | Command palette |
| F2 (held), or holding Compare | With Settings open: show the tab as it was when Settings opened |

Every action can be rebound, unbound or given more shortcuts in Settings → Keys (or `[keys]` in
`etherm.toml`: `"ctrl+shift+t" = "new_tab"`, `"ctrl+w" = "none"`, `"shift+enter" = { send =
"\u001b\r" }`). Conflicts and unknown names are listed on that page. The ≡ menu shows each item's
current shortcut and one "New tab" entry per profile.

## Settings

Ctrl+, opens Settings as a drawer on the right of the window, over the live tab, so each change shows
in the tab while you make it. Everything is saved to `etherm.toml` half a second after the last change
(only the keys that differ from the default, keeping comments and anything else in the file);
there is no Save button.

- **Keyboard**: Up / Down move between rows, Left / Right change a choice, a number or a toggle,
  Enter opens a list or edits a field, Delete or Backspace resets a row, Ctrl+Up / Ctrl+Down change
  section, Tab cycles search → rows → sections → footer, Ctrl+F searches (words match labels, keys, help and choices; `fs` matches "Font
  size"), Ctrl+Z / Ctrl+Y undo and redo, Esc closes a popup, then the search, then the drawer.
- **Lists** (schemes, fonts): arrows preview in the tab, Enter keeps, Esc goes back. Type to filter
  when the list is long. Colors open a picker with the scheme's colors, a hex field and H/S/L sliders.
- **Changed rows** have an accent bar and a reset button; each section shows "N changed" and "Reset
  section"; the footer has Undo, Redo, "Revert all" (back to how it was when Settings opened), and
  opens `etherm.toml` or its folder.
- **Cover page**: instead of Sample it has **Preview**, on as soon as you open the page: a whole new
  window, shrunk to fit left of the drawer, with the cover and the prompt. See
  [Preview](#preview).
- **Ctrl+Shift+S** opens the same drawer over the tab in **This tab** on every page, Cover included,
  for editing what you see right now (font, colors, cursor, padding, cover, live overlay) on the real
  terminal. Sample and Preview are still there if you click them.
- **This tab / Sample**: Sample replaces the grid with sample output (ls, git diff, logs, the 256
  colors, text styles, box drawing, icons) to judge a scheme or a font.
- **Compare**: hold F2 or the Compare button to see the tab as it was before.
- **Import a color scheme**: the button after "Color scheme", or drop the file on the window: Windows
  Terminal JSON, iTerm2 `.itermcolors`, base16 YAML, Ghostty and Alacritty. It lands in
  `~/.config/etherm/schemes/` and becomes the scheme. "Import from Windows Terminal" (Profiles) reads
  its `settings.json` (without changing it) and adds its profiles and schemes.
- **Profiles**: the built-in shells (PowerShell, Windows PowerShell, Git Bash, WSL, cmd) plus your
  own (`[profile.<id>]`: name, command line, start folder, hidden). A profile can override settings
  for its tabs: `[profile.lab.appearance] scheme = "..."`. Per tab: color scheme, font and size,
  `[appearance]` (contrast, bold, faint), `[cursor]` and highlighting (`[profile.lab.highlight]
  profile = "network"`, its groups, tones and rules). Per window, whatever tab is showing: `[window]`
  (margin, padding, border, opacity, backdrop, scrollbar, unfocused dim), tabs, keys and the rest.
  The default profile opens with `etherm` and "+ New tab"; `etherm <id>` opens another.
- **Font features**: a checklist of the single-glyph OpenType features the font has (slashed zero,
  stylistic sets, character variants); "Edit as text" for `-calt` or one it doesn't list.

**Command palette** (Ctrl+Shift+P): type to find any action (with its shortcut), "New tab: <profile>",
"Color scheme: <name>" and "Font: <name>" (previewed while selected, Enter keeps, Esc goes back), the
values of any choice or toggle, "Settings: <row>" to jump to a row, and "Settings: edit as JSON",
"copy as JSON" and "paste from JSON".

### Settings as JSON

To carry the settings to another Etherm (or Ethereon) installation, or to edit them in an editor,
they also come as JSON, not YAML, because a pasted JSON doesn't depend on its indentation. The JSON
has one object per table of `etherm.toml`, with only what differs from the default:

```json
{
  "$schema": "./etherm.schema.json",
  "font": { "size": 13 },
  "startup": { "load_time": true },
  "prompt": { "engine": "file", "config": "~/themes/mine.omp.json", "show": { "git": false } },
  "keys": { "ctrl+shift+t": "new_tab" },
  "profile": { "lab": { "command": "ssh lab", "font": { "size": 14 } } }
}
```

- **Edit as JSON** (Advanced, the footer's "JSON" button, or the palette) writes `etherm.json` and
  `etherm.schema.json` next to `etherm.toml` and opens it. VS Code reads the schema: it completes the
  keys, shows each one's help and default, and marks the values that don't fit. While `etherm.json`
  exists, the two files say the same: whichever was edited wins (`.etherm.sync.json` keeps what they last agreed on). The JSON is copied into the TOML
  (only the keys that change, comments stay), or a newer TOML rewrites the JSON. A JSON with an error
  changes nothing, and the notice says where (`etherm.json:2:24: ...`). Delete `etherm.json` to stop.
- **Copy settings as JSON** puts the same text on the clipboard. **Paste settings from JSON**
  replaces every setting with the clipboard's (what it leaves out goes back to its default). Ctrl+Z
  undoes it, and a JSON with an error pastes nothing.
- From the command line: `etherm --export-config <file>` and `etherm --import-config <file>`.

Paths in it are copied as they are; `prompt.config` accepts `~` and `%VARIABLES%`, so it still points
at the right file on another PC.

## Style

Read from `~/.config/athanor` (`theme`, `palette`, `palettes.json`), the files `theme` writes, unless
`~/.config/etherm/etherm.toml` says otherwise (`etherm --print-config --defaults <file>` writes the
commented reference; `ETHERM_CONFIG_DIR` points elsewhere, which tests use). Etherm checks those files
every 250 ms and reloads like Windows Terminal does; a mistake in `etherm.toml` keeps the previous
settings and shows `etherm.toml:line:col: ...` at the bottom of the grid.

The look starts from `[appearance] preset` (Settings → Appearance → Preset); anything set by hand wins
over it:

- **`modern` (default)**: a plain shell. The Etherm Modern scheme (background `#101114`, text `#E4E4E7`,
  every readable color at 4.5:1 or more), JetBrains Mono at 11 pt with Symbols Nerd Font Mono and
  Consolas, 120x30 cells, no cover. It reads none of athanor's files.
- **`athanor`** (`auto` in older files still means this): follows athanor's theme, cover included.
- **`ethereon`, `athanor-pxplus`, `dark-plus`**: one of athanor's looks, fixed. **`none`**: no preset.

With the `athanor` preset:

- **athanor theme**: the terminal looks like Ethereon's with its Neovim theme
  (`[data-theme="neovim"]` in `apps/ethereon/src/styles/themes.css`, xterm.js options in
  `TermPane.svelte`): background `#0c0c0c`, text `#d4d4d4`, cursor `#d0d0d0`, its 16 ANSI colors,
  block cursor, JetBrains Mono at 14 CSS px (scaled by the monitor's DPI) with Symbols Nerd Font Mono
  for icons (only in Ethereon's unicode-range), then Consolas and Windows' fallback (❯ comes from
  Segoe UI Symbol, as in Ethereon). An icon followed by a space also uses that cell, as in Windows
  Terminal and WezTerm, so it keeps the letter's size (oh-my-posh's GitHub cat); otherwise it is
  centered and shrunk to fit its cell. 185x44 cells, the grid of the reference screenshot. The athanor
  palette still drives what the shell prints in truecolor (cover, oh-my-posh, PSReadLine).
  `ETHERM_STYLE=athanor` brings back the previous look: the palette's colors, PxPlus IBM VGA 8x16
  with Hack Nerd Font Mono, no antialiasing, 164x46 cells.
- **illusi0n theme, or no athanor files**: Dark+ and Hack Nerd Font Mono.

The fonts are embedded in the exe (JetBrains Mono latin and latin-ext, regular and bold, as woff2 from
`@fontsource/jetbrains-mono`, OFL; Symbols Nerd Font Mono from `apps/ethereon/src/fonts`, MIT), so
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

### Appearance settings

Every default reproduces the look above pixel for pixel (no file and an all-defaults file give the same
captures as etherm-v0.3.0); every extra is off until set. All apply live.

- `[font]`: `weight` (100-900) and `bold_weight`; `italic` = `font` (the family's italic, synthetic if
  it has none), `synthetic` or `none` (upright); `line_height` and `cell_width` (multipliers of the
  measured cell: the glyph stays centered and the underline follows the baseline); `features`
  (OpenType tags such as `zero`, `ss02`, `cv05`, `-calt`). Ligatures are not supported: the atlas
  draws one cell at a time. The embedded JetBrains Mono is the web subset and has no optional
  features; installed fonts (Cascadia, Consolas, a full JetBrains Mono under another name) do.
  `render::monospace_families()` and `render::font_features(family)` list what the settings UI can
  offer (installed monospace families via `IsMonospacedFont`; single-substitution features from the
  font's GSUB table).
- `[cursor]`: `shape` (`block`, `bar`, `underline`, `hollow`; what DECSCUSR 0 goes back to, so vim
  and PSReadLine can still change it), `blink` and `blink_ms`, `color` and `text_color` (scheme
  references like `cursor`, `bg`, `ansi.4`, or `#rrggbb`), `unfocused` (`hollow`, `same`, `hidden`).
- `[appearance]`: `scheme_light` (a scheme used while Windows' apps are in light mode, followed
  live through `WM_SETTINGCHANGE`), `minimum_contrast` (WCAG ratio, 1 = off; like Windows Terminal's
  `adjustIndistinguishableColors` and iTerm2's minimum contrast: text colors move toward white or
  black just enough), `bold_is_bright`, `faint_mix` (how far faint text goes toward the background).
- `[window]`: `margin` and `padding_top/right/bottom/left` (CSS px of the panel), `border`, `radius`,
  `scrollbar` (`auto`, `always`, `never`), `opacity` (the background only; text, images and
  colored cells stay opaque), `backdrop` (`acrylic`, `mica`, `mica-alt` behind a see-through
  background, as Windows Terminal's `useAcrylic` / Mica), `unfocused_dim` (the grid fades toward
  the background without focus).
- `[tabs]`: `icon` (`terminal`, `shell`: the shell's logo from Symbols Nerd Font Mono, `none`),
  `title` (`folder`, `osc`: what the shell sets with OSC 0/2, `shell`), `close_button` (`auto`,
  `hover`, `active`, `never`), `max_width`, `new_tab_label`, `menu_button` (its actions keep their
  shortcuts), `badge_activity` (a dot on background tabs that printed something since they were
  last seen) and `badge_exit` (a red dot when the last command failed, from the OSC 133 marks).

How see-through works: below `opacity` 1 the renderer switches to a DirectComposition swap chain
with premultiplied alpha (the opaque one stays as it was, so the default costs nothing), the shader
lowers the alpha only where the cell's background is the terminal's own, and the title bar becomes
a dark tint over it. `DWMWA_SYSTEMBACKDROP_TYPE` sets the material; Windows paints it solid while
the window is inactive.

Frame cost (HUD, 185x44 under continuous output, unfocused, release): defaults 0.60 ms; contrast
0.71; dim 0.67; opacity 0.79; acrylic 0.72; tab extras 0.59; everything at once 0.65. The
prompt marks show on the bar whenever the bar shows (also with `scrollbar = "always"`): the mark
list is kept up to date incrementally (`Emu::marks`, see "Output"), so it no longer costs 5 ms a frame
under output.

## Shell integration and underlines

The shell marks its prompts with OSC 133 (`A` prompt start, `B` prompt end, `C` command start,
`D;code` command end), as Windows Terminal, VS Code, WezTerm and Ghostty read them. oh-my-posh sends
them with `"shell_integration": true` in the theme (set in `athanor.omp.json` and `illusi0n.omp.json`;
Windows Terminal reads them too and Ethereon ignores them, so nothing changes there). Etherm shows:

- a thin line in the left margin at each prompt: gray while there is no result (the current prompt,
  a running command, an empty line), green when the command ended with 0, red otherwise. The colors
  are the palette's (`dim`, ANSI green, ANSI red; `Palette::mark` in `config/mod.rs`);
- the same marks on the scrollbar while it is visible;
- Ctrl Up / Ctrl Down to jump between prompts, and a click on a mark to select its command's output.

The mark lives in the grid, like the Sixel cells: a private zero-width character on the first cell
the prompt writes, so it scrolls, reflows and clears (`Clear-Host`) with the text. Copying leaves it out.

Underlines: SGR 4 and 4:1 to 4:5 (single, double, curly, dotted, dashed), in their own color with
SGR 58 (`58;5;n`, `58;2;r;g;b`, also with colons) and back to the text color with SGR 59.

## Output: highlighting, hints, links, paste, bell

Everything here is in `etherm.toml` (`etherm --print-config` lists every key with its help). With no
file, Etherm behaves as before; the extras below start off.

- **Highlighting** (`[highlight]`): the rules are Ethereon's (`highlight.ts`), by shell: `profile =
  "auto"` picks Windows or Linux rules from the shell; `"network"` uses only the switch/router rules
  (IOS/Junos/MikroTik prompts, `%LINK-3-UPDOWN` by severity, up/down/err-disabled, non-zero error
  counters, interface names, `shutdown`, config keywords). `[highlight.groups]` turns each group on or
  off (`network = true` adds the network rules to any profile, for `ssh` from PowerShell);
  `[highlight.tones]` maps the six tones and `dim` to colors. Only text that arrived without its own
  color is painted. Your rules go first:

  ```toml
  [[highlight.rule]]
  regex = 'prod-\w+'      # smart case: lowercase matches any case
  fg = "bg"
  bg = "red"
  bold = true

  [[highlight.rule]]
  regex = 'vlan (\d+)'
  group = 1               # paint only the capture
  fg = "#e5c07b"
  underline = "curl"      # none, single, double, curl, dotted, dashed
  shells = ["bash"]       # only in these shells (empty: all)
  ```
- **Hints** (`[hints]`, Ctrl Shift Space): what each label does (`action = "copy"`, `"paste"`,
  `"open"`), the label letters, which kinds are offered, and your own patterns
  (`[[hints.pattern]] regex = 'pod/([a-z0-9-]+)'`, `group = 1`). The nearest to the cursor get the
  shortest labels.
- **Links** (`[links]`): URLs and OSC 8 links open with Ctrl click: web, mail, files of this PC and editors
  (`vscode:`, `cursor:`, `zed:`...). Any other kind of link stays closed and a notice says why; programs and
  scripts are shown in Explorer instead of run. `[[links.rule]]` turns text into a
  link (`regex = 'INC\d{7}'`, `url = "https://desk.example.com/ticket/$0"`; `$1`, `${name}`; the result
  must be http or https). `paths = true` makes Windows paths links too, with `:line:col`; `editor =
  'code -g "{path}:{line}:{col}"'` opens them in an editor (run directly, without a shell). Output never
  runs anything: a program or script (`.exe`, `.ps1`, `.bat`, `.lnk`...) is shown in Explorer instead of
  opened.
- **Selection** (`[selection]`): `copy_on_select` (PuTTY style), `smart` double click (takes the whole
  URL, IP with mask or port, MAC, path, UUID or interface), `word_delimiters`, and what right click does.
- **Paste** (`[paste]`): ask before pasting several lines (`warn_multiline = "auto"`: only when the
  shell would run each line, i.e. without bracketed paste), more than `warn_bytes`, risky commands
  (`warn_dangerous`: sudo, su, rm -rf, dd, mkfs, shutdown, reboot, `reload`, `write erase`, `erase
  startup-config`, `delete flash:`, Remove-Item -Recurse, Stop-Computer, kubectl delete...) or your
  `warn_regex`. The question is a bar at the top: Enter pastes, Esc cancels. `trim_final_newline`,
  `strip_controls`, and `bracketed = false` for shells that mishandle it. With an image and no text on
  the clipboard, Ctrl+V sends `image` (`"alt-v"` by default, how Claude Code pastes images on Windows;
  `"ctrl-v"` or `"none"`).
- **Drag and drop**: files and folders dragged from Explorer onto a terminal are typed at the
  cursor, like Windows Terminal: several separated by a space, no space at the end, through bracketed
  paste when the app asked for it. Each path is quoted for the shell in front: PowerShell
  `'C:\a b\c.txt'` (only when needed: spaces, `'`, `$`, `` ` ``, `&`, parentheses, braces, `;`, `,`,
  `@`, `#`; a `'` inside is doubled), cmd `"C:\a b\c.txt"` (spaces and the characters `cmd /?`
  lists), WSL `'/mnt/c/a b/c.txt'` (and `\\wsl.localhost\Ubuntu\home` → `'/home'`), Git Bash / MSYS2
  `'/c/a b/c.txt'`, Cygwin `'/cygdrive/c/...'` (always single quotes, `'` as `'\''`). The shell in front
  is the tab's, or the last one it started (pwsh → wsl, pwsh → cmd); a program that is not a shell
  (Claude Code, python) keeps the tab's quoting. Over `ssh`, `plink`, `telnet`, `mosh`, `kubectl`,
  `oc`, `docker` or `podman` nothing is typed: a local path means nothing there, and the bar says
  "Local files can't be dropped on a remote shell". Dropped text and links (from a browser, an editor)
  are pasted like Ctrl+V, with the `[paste]` questions. While dragging, the terminal gets a border
  and a bar ("Insert 3 paths") in the theme's accent color (red when it can't drop), and Explorer's
  drag image says "Insert path in PowerShell". With Settings open, dropping imports as before (a
  scheme, an oh-my-posh config, or an image, video or folder as the cover). `[paste] drop =
  "windows"` types the Windows paths as Windows Terminal does (double quotes only around spaces);
  `"off"` turns dropping off. In Ethereon the pane under the mouse gets the drop (each pane is its
  own drop target), and after the drop the window comes to the front with the keyboard in that pane.
- **Bell** (`[bell]`): flash and taskbar blink as before, plus `sound` and `background_tabs`.
- **Commands** (`[commands]`, needs OSC 133 `C` and `D`, which oh-my-posh sends): `show_time = "last"`
  or `"all"` writes how long each command took at the right of its prompt line ("2.3 s", in red "exit 1
  · 405 ms" when it failed), from `min_time_s`; `notify_after_s` blinks the taskbar (and beeps with
  `notify_sound`) when a long command ends while you are in another window or tab.
- **Triggers** (`[[triggers.rule]]`): a regex on each new output line (not in vim/htop) does `action =
  ["taskbar", "sound", "flash", "bell"]`, at most once every 2 seconds per trigger. They never run
  commands or type anything. For example `regex = '%LINK-3-UPDOWN|BGP.*Down'`.
- **Search** (`[search]`): `regex`, `case` and `highlight_all` set how the bar starts.
- `[terminal]`: `scrollback` lines, `wheel_lines` per wheel notch, `osc52 = "off"` to stop programs from
  writing the clipboard.

## Shell settings (PSReadLine and prompt)

`[psreadline]`, `[psreadline.colors]`, `[psreadline.recipes]`, `[prompt]`, `[prompt.show]` and
`[prompt.colors]` in `etherm.toml` (the PSReadLine and Prompt sections of the settings) configure
PowerShell from Etherm. Every option starts at `auto`, which means "whatever your profile does": the
colors your profile sets from the athanor palette, its Ctrl+F switch between inline and list
predictions, its oh-my-posh theme. Only what you change is applied, on top of the profile.

- **PSReadLine**: prediction source and view (inline gray text or the list under the line), the key
  that switches between them (auto: the profile's Ctrl+F; setting another one moves the profile's
  switch there; F2 always works), edit mode (Windows, Emacs, Vi; the profile's own key handlers, oh-my-posh's
  and Etherm's survive the switch), Vi mode indicator (Etherm's: block cursor in command mode, bar
  when inserting), bell, completion tooltips and threshold, word delimiters, history (size,
  duplicates, cursor at the end, case, when it's saved, a regex of lines never saved), one color per
  token (19, as a `ColorRef`: `fg`, `ansi:7`, `#rrggbb`...), and recipes from PSReadLine's
  `SamplePSReadLineProfile.ps1` (prefix history search on Up/Down, MenuComplete on Tab, Ctrl+Right
  accepts a word, smart pairs, Alt+W, Alt+(, Alt+', Alt+%).
- **Prompt**: `engine = "custom"` switches to Etherm's copy of the athanor theme
  (`~/.config/etherm/shell/prompt.omp.json`, made once from `~/.posh/themes/athanor.omp.json`, which is
  never touched); Etherm writes `etherm.omp.json` from it with the segments shown or hidden
  (`[prompt.show]`: user, path, git, python, node, status, duration, time, admin, os, shell, dotnet, go,
  rust, docker, kubectl, aws, az, battery, sysinfo), the right side on or off, a newline before the
  input, the symbol, the path style, the time format, git fetch status, the window title, the
  transient prompt and nine colors. The Prompt page then lists the copy's segments per side
  (`shell::prompt::PromptDoc`, which keeps fields it doesn't know): open one to show or hide it and
  set its template, text and background colors (`p:name` from the theme's palette, Left / Right step
  through it, or `#rrggbb`), style and side; Alt+Up / Alt+Down reorder, Delete removes, "Add a
  segment" picks from the catalog. These edits write `prompt.omp.json` at once (Ctrl+Z and "Revert
  all" don't cover them).
- **Your own oh-my-posh config**: `engine = "file"` with `[prompt] config = "<path>"` (~ and
  `%VARIABLES%` work) uses any oh-my-posh JSON, like a theme from oh-my-posh's themes folder. "Choose
  an oh-my-posh config file" on the Prompt page picks it, and dropping a `.omp.json` (or any JSON with
  `blocks`) on the window does the same. The file is never written; Etherm watches it like
  `etherm.toml`, so saving it redraws the prompt in open tabs. The options above apply on top, except
  that the segments Etherm only adds (admin, os, shell, ...) are not taken out of it.
- **No oh-my-posh**: `engine = "off"` unloads oh-my-posh in the session (its own module cleanup puts
  back PowerShell's prompt and the Enter, Ctrl+C and Space keys it took) and leaves `PS C:\folder> `,
  with the OSC 133 marks and the folder (OSC 9;9) oh-my-posh used to send, so prompt marks, command
  durations and "new tab in this folder" keep working. Picking a prompt again brings back the
  profile's (`Set-ShellTheme`) or Etherm's.
- **Sample** on these pages shows the shell sample with the prompt oh-my-posh renders from the current
  settings (150 ms after the last change, on a thread), sized to the columns beside the drawer.
- **`theme`** (athanor's command in the profile) puts its own colors and prompt back; `etherm.ps1`
  wraps the profile's `Complete-ShellTheme` once per session so Etherm's choices are applied again
  right after, and the new theme's colors become what `auto` returns to.

How it reaches the shell:

- Etherm writes `~/.config/etherm/shell/etherm.ps1` (only when something isn't `auto`; at startup, with
  everything `auto`, it deletes it). It's one `& { }` block: the chosen values on top and
  `shell/runtime.ps1` (plus `shell/omp.ps1` when there is a custom prompt) below, which remembers each
  value it replaces and puts it back when the option returns to `auto`. Texts go as single-quoted
  literals (typographic quotes doubled too), colors are built from numbers and key handlers come only
  from the recipe catalog, so nothing from the config runs as code.
- Your PowerShell profile loads it through a marked block (`shell/hook.ps1`) that "Connect to my
  profile" (first row of the Prompt and PSReadLine pages, with the block's state) appends after
  showing the change in a dialog; the profile before it is saved next to it as
  `Microsoft.PowerShell_profile.ps1.bak-etherm-YYYYMMDD-HHMMSS`. "Disconnect" removes the block.
  `etherm --connect-profile` / `--disconnect-profile` do the same from a console (`--yes` skips the
  dialog). The block does nothing outside Etherm (`TERM_PROGRAM=Etherm`); inside, it checks whether
  `etherm.ps1` exists and registers Ctrl+Alt+Shift+F11. With `ETHERM_TEST=1`, `ETHERM_PROFILE` points
  the buttons at another file.
- When a shell option changes, Etherm sends Ctrl+Alt+Shift+F11 to every PowerShell tab waiting at its
  prompt (OSC 133 `B` seen, nothing typed since, not in the alternate screen); PSReadLine reloads
  `etherm.ps1` and redraws the prompt. A tab running a command gets it as soon as its next prompt
  appears.
- `etherm --shell-sample <file> [--cols=N]` writes the settings' preview: a few lines with past and
  current prompts (oh-my-posh `print`, 2 s limit, Etherm's palette fallback), both prediction views,
  a continuation line, a history search, a selection and an error, in the colors that would apply.

At startup the block alone costs ~2 ms (a file check and one key handler). Applying PSReadLine
options in a fresh pwsh costs ~70 ms of cold PowerShell, so without a custom prompt `etherm.ps1`
only registers a one-shot timer event (~10 ms) and applies the rest once PSReadLine is waiting for
keys, right after the first prompt is on screen (keys typed meanwhile are processed afterwards, with
the new bindings). A custom prompt has to be in place before the first prompt, so that case runs
inline (a second `oh-my-posh init`, from a cached line like the profile's). `bench/shell-settings.ps1`
measures the four cases against a copy of the profile. Prompt on screen, release, medians of 12 on
the desktop while it was busy (~65 % CPU from other programs): profile copy 922 ms, with the block
931 ms, plus PSReadLine options and recipes 969 ms, plus a custom prompt 1039 ms.

## Cover

What a new window shows at the top before the prompt: an image next to lines of system info, like
fastfetch, with an image that keeps moving. Settings → Cover, or `[cover]` in `etherm.toml`.

`[splash]` is the old name of `[cover]` (and `[startup] splash` of `[startup] cover`): it is still read
the same way, with `[cover]` winning key by key if both are there, and the next save from Settings
rewrites it as `[cover]`, comments included.

`[cover] preset` is the starting point; everything set by hand wins over it, and every option left on
`auto` comes from it:

| Preset | What it is |
|---|---|
| `auto` (default) | Nothing, or `fetch` as soon as anything else in `[cover]` is set (an image, a line). With the `athanor` look ([Style](#style)), athanor's or illusi0n's, following athanor's theme (`~/.config/athanor/theme`) |
| `athanor` | athanor's cover, the same bytes as `splash.ps1` (window of at least 120x43). With `[cover.media]` set, that image replaces the engraving; with only its style set (characters, dithering, effects...), the engraving is drawn that way |
| `illusi0n` | `~/.config/fastfetch/config.jsonc` (the Hardware, Software and Uptime boxes, with their trees and colors) next to anifetch's black hole (`blackhole.mp4`, braille, only foreground), playing for as long as it is on screen |
| `fetch` | neofetch's lines next to a generated black hole |
| `dashboard` | Boxes with usage bars and the day (moon, planetary hour, card) next to a plasma |
| `minimal` | Four lines, no image |
| `media` | Only the image |
| `design` | The design named in `[cover] design`: a folder of files that draws whatever it wants. See [Designs](#designs) |
| `off` | Nothing |

`[startup] cover = "off"` still turns it all off. `[cover] shells` says which shells get it
(PowerShell by default; empty: all), `tabs = "all"` puts it in new tabs too, and `layout`, `valign`,
`gap` and the paddings place the image and the info. When the window is too narrow, the image goes
above the info; when it is too short, the image shrinks.

`keep_on_clear` (on by default; Settings → Cover → "Keep on clear") keeps the cover when the shell
clears the screen (`clear`, `cls`, `Clear-Host`, Ctrl+L): the commands and their output go, the cover is
drawn again at the top, still moving, and the prompt continues below it as in a new tab. Tabs without a
cover are not affected. ConPTY doesn't know: after a clear it puts its row 1 at the top,
so until the output pushes the cover into the history Etherm moves ConPTY's rows down by the cover's
height (`emu.rs`, `Lift`). When the design no longer fits the window, a clear is a plain one. Off: a clear
takes the cover too.

The cover on screen follows the size of the window or the pane: it is built again for the new size and
replaces the old one in its own rows, also in the history, so the drawing stays centered and a design
changes to its narrow layout while the border is dragged (`emu.rs`, `refit_cover`, `Emu::redraw_cover`).
The shell's rows and the cursor don't move, so ConPTY, which sees the cover's rows as empty, doesn't notice.
When the last build took under 5 ms it happens before the frame is drawn; otherwise in the background, only
for the newest size. In a window smaller than the design's `min`, the cover for that minimum is cut at the
edge. It stays as it was when a program wrote over it, while an alternate screen program (vim) is open, or
when the new one needs more rows.

Its rows are never reflowed like text: when the grid narrows each one is cut at the edge and what does not
fit is kept aside (`Emu::resize`). Reflowed, they would split in two: the panel would land on the drawing,
the marker cells an overlay looks for would no longer be one per row, and ConPTY would end up rows away from
the grid. A cover still being built when the size changes is built again for the new one before it goes in
(`pty.rs`).

### Designs

A design is a folder in `~/.config/etherm/designs/<name>/` with a `design.json` (texts, data, images, colors and
where each goes) and, if it wants, shaders: to draw an image, to go from one image to the next, or to paint over
the whole terminal (the **overlay**: a pet, rain, a CRT). Nothing is compiled into Etherm, and saving a file
shows the change in the open tabs (the overlay) and in the next ones (the cover).

Designs come in two kinds, and Settings lists each where it works:

- A **cover** (gargantua, ronin, sailboat...) has a cover: the text panel and the marker cells its overlay draws
  its art on. **Design** lists only covers.
- An **effect** (a pet, a sea behind the text, caret trails, `mascot`, `music`) is only an overlay, with no cover
  text: it draws over the whole terminal. **Live overlay** lists only effects.

What makes one or the other is in its `design.json` ([docs/etherm-designs.md](../../docs/etherm-designs.md#a-cover-or-an-effect)).
A design whose `design.json` can't be read is in neither list. A value already in the config that is not of its
list (an effect as Design) still shows in its row, with a note such as "not a cover".

```toml
[cover]
preset = "design"
design = "ethereon"   # a cover
render = ""           # empty: the design's default; one of its modes (hd, dots...) or original, ascii, dither, dots

[live]
overlay = "gloamwater" # an effect that lives over the whole terminal all the time, on top of the cover's art
```

**Live overlay** (Settings → Cover → Live overlay) runs alongside the cover design's own overlay instead of
replacing it: the cover design keeps its art at the top of new tabs, and the live one goes on over the whole
terminal before and after the cover scrolls away, in every tab, with any cover or none.

`[cover] overlay` is the older way, from before Live overlay. It still works as it did: `auto` (the default) is
the design's own overlay, `off` none, and a design's name takes the place of the design's own overlay, so the
design's art is gone (its marker cells are drawn blank). Settings has no row for it while it is `auto`. Set to
anything else, the Cover page shows it with a notice saying what it does and, for another design's name, a
**Move to Live overlay** button: it sets `[live] overlay` to that design and `[cover] overlay` back to `auto`, saved
like any other change (Ctrl+Z undoes it). Etherm never moves it by itself; `events.log` notes it once per process.

**Render** (Settings → Cover → Render) picks how the design is drawn: one of the modes the design brings (the
same ship as a realistic render or in dots) or one that works with any design, redrawing what its overlay draws
as letters (ASCII), a few colors with ordered dithering (Dither) or round dots (Dots), only over the drawing (the
panel beside it stays sharp). Each design remembers its own choice (`[cover.render_by_design]`).

An overlay that draws on its design's cover does not look for it: Etherm finds the cover's marker cells in the
grid once per change of the grid (new output, scroll, resize, a clear, a write over its rows) and gives every
overlay where it is (`CoverOn`, `CoverRect`, `CoverLayout`..., `cover/place.rs`).

`etherm --check-design <name or folder> [--render mode] [--live design] [--output lines]` says what is wrong with one and draws it to PNG files without opening a
window. How to write them, with every key and what a shader receives:
[docs/etherm-designs.md](../../docs/etherm-designs.md). [`designs/ethereon`](designs/ethereon) is an example, and
[`designs/mascot`](designs/mascot) a mascot that takes any sheet of sprites and
[`designs/music`](designs/music) bars that follow what the PC is playing (an overlay can hear the default output,
never the microphone): copy them to the folder above to use them.

### Preview

Settings → Cover shows how a new window would look, and every change shows at once: dragging a slider,
moving over the options of a list (Esc goes back), effects, info lines. A video keeps playing while its
style changes: only the style is redone, the file is not opened again.

- **Choose an image or video** and **Choose a folder** open Windows' dialogs; dropping a file or a folder
  on the window does the same. The options that would hide it (an animation, the cover off, a layout with
  no image) go back to their default.
- **Replay** (below the preview, and as a row) plays it from the start, like opening another window: the
  next engraving with athanor, the next file of a folder. It doesn't touch athanor's playlist.
- Below the preview: the size of the window it shows and, if nothing would show, why.
- **This tab** shows the terminal again. Settings opened with Ctrl+Shift+S starts here, with no preview.

### The image (`[cover.media]`)

- **Source:** `source` is a PNG, JPEG, BMP, TIFF, ICO, HEIC or AVIF (whatever WIC can open), a GIF or
  animated WebP, a video (MP4, MOV, MKV, WebM, AVI, WMV: Media Foundation, decoded and scaled by the GPU),
  a `.six` Sixel file or a folder (one file from it, kept for the whole process). `~` and `%VARS%` work.
- **Generated:** `generator` is an animation drawn with no file: `blackhole` (a Schwarzschild black hole:
  light rays bent once at start, then a rotating disk with Doppler beaming), `plasma`, `starfield`,
  `matrix`, `fire` (Doom's), `donut` (donut.c), `life`, `tunnel`, `metaballs`, `reaction`
  (Gray-Scott), `voronoi`, `waves`.
- **Drawn with** (`render`): `pixels`, or terminal symbols like chafa: `half` ▀, `quadrant`, `sextant`,
  `octant`, `braille`, `ascii` (by brightness, with `ramp`), `edges` (`/ \ | _` along edges) and `shade`
  ░▒▓█. The symbols are drawn into the image, so they need no font support. `fg_only` leaves the cell
  background transparent (chafa's `--fg-only`) and `threshold` decides which dots stay on.
- **Colors:** `full`, `scheme` (the 16 colors of the scheme), `duotone` and `mono` (with `color` and
  `color2`), `gray`, `levels` (few levels per channel). `dither`: Bayer 2, 4 and 8, noise (interleaved
  gradient noise: still in video) and error diffusion (Floyd–Steinberg, Atkinson, Sierra Lite, JJN,
  Stucki, Burkes). Then brightness, contrast, saturation, gamma, hue and invert.
- **Effects** (`[[cover.effect]]`, in order, each with a strength): `crt`, `scanlines`, `chromatic`,
  `glitch`, `vhs`, `grain`, `vignette`, `roll`, `bloom`, `edges`, `engrave`, `halftone`, `pixelate`,
  `posterize`, `sharpen`, `mirror`, `flip`, `rainbow`, `pulse`. The ones that move turn a still image
  into an animation.
- **Animation:** `animate` (`always`, `once`, `off`), `speed`, and `fps` for generated animations.

```toml
[cover]
preset = "illusi0n"

[cover.media]
render = "octant"
dither = "atkinson"

[[cover.effect]]
name = "crt"
strength = 0.4
```

**How it moves.** The image is a *live image*: Etherm writes its cells into the grid once (OSC
`9271;live;<id>`, which any other terminal ignores) and only the texture behind them changes. The shell,
ConPTY and the scrollback never see it move: it scrolls with the text, goes into the scrollback and
`Clear-Host` erases it like any image, with no flicker. A thread per image decodes and styles the
frames; if the whole loop fits in 96 MB (run-length packed), it is kept and later loops cost nothing
but the upload. The clock only runs while the image is drawn: scrolled away, in a tab behind or with the
window minimized, it stops and its thread sleeps after 1.5 s. The resident window redraws the cover
every minute with the same image.

### The info (`[cover.info]` and `[[cover.module]]`)

Each `[[cover.module]]` is a line: `type`, and optionally `key`, `format`, `key_color` and
`value_color` (`ansi:0`–`ansi:15`, `#rrggbb`, `fg`, `accent`... or `green`, `bright-blue`, `gray`).
Empty `key` or `format` means the module's own; `key = " "` hides the key. A format takes the
module's `{fields}`, `{#color}` to change color and `{#}` to go back. `{tree}` in a key becomes
`│ ├` (or `└ └` on the last line before a box end, an empty line or another box).

| Type | Fields (default format first) |
|---|---|
| `title` | `{user}@{host}` |
| `os` | `{name} {arch}`, `{version}`, `{build}` |
| `host` | `{name}`, `{vendor}`, `{family}`, `{computer}` |
| `kernel` | `WIN32_NT {version}` |
| `uptime` | `{pretty}`, `{days}`, `{hours}`, `{minutes}` |
| `age` | `{days} days`, `{years}` (since Windows was installed) |
| `packages` | `{count}` (installed programs) |
| `shell`, `terminal` | `{name} {version}` |
| `font` | `{name} ({size}pt)` |
| `de`, `wm`, `theme`/`wmtheme` | `{name}`; theme: `{system}`, `{apps}`, `{accent}` |
| `cpu` | `{name} ({threads}) @ {freq}` |
| `gpu` | `{name}`, `{vram}` |
| `memory`, `swap`, `disk` | `{used} / {total} ({percent})`, `{free}`, `{bar}`; disk: `{mount}`, `{fs}` |
| `display` | `{width}x{height} @ {hz} Hz` |
| `battery` | `{percent} [{status}]`, `{bar}`, `{value}` |
| `locale`, `timezone`, `keyboard`, `localip`, `processes`, `user` | `{name}` / `{ip}` / `{count}` |
| `bios`, `board` | `{version} ({type})`, `{vendor}`, `{date}` / `{name} ({vendor})` |
| `datetime`, `date`, `time` | `{year}-{month}-{day} {hour}:{minute}:{second}`, `{weekday}`, `{month-name}`, `{day-ordinal}` |
| `cwd`, `git` | `{path}`, `{full}`, `{name}` / `{branch}` |
| `moon`, `planet`, `card` | athanor's: `{phase}`, `{age}`, `{lit}` / `{day}`, `{hour}` / `{number} {name}`, `{attribution}` |
| `box`, `end` | A box (its title in `format`) and its end |
| `break`, `separator`, `text` | An empty line, a rule, free text (`format`) |
| `colors` | `{blocks}` (two rows), `{circles}`, `{squares}`, `{diamonds}` |

A line with no data (no battery, no git) is left out, like fastfetch. Percentages are green, yellow and
red. Everything is read with direct calls (registry, `GlobalMemoryStatusEx`, `EnumDisplaySettingsW`,
`GetSystemPowerStatus`...), no WMI and no processes: all modules together take a few milliseconds, on
the cover's thread while the window is created.

`[cover.info]` has the separator, a key width to line values up, the default colors, the boxes (`none`,
`single`, `round`, `double`, `heavy`, `dashed`, `ascii`; with or without sides; a fixed width; the title's
position), the tree style and the bars (`bar_width`, `bar_chars`).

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
mouse leave tracking is off there, so hover can be tested with posted `WM_MOUSEMOVE` messages. Ctrl
shortcuts can't be posted (Etherm reads `GetKeyState`), so test mode also takes `WM_APP+20`: wparam 1
opens Settings (lparam = section index + 1), 2 the palette, 3 a key (lparam = vk | mods << 16; 1
Shift, 2 Ctrl, 4 Alt), 4 closes both, 5 toggles Sample (or Preview), 6 compares (lparam 1 / 0), 7 drops the file in `ETHERM_TEST_DROP`.
`ETHERM_TEST_OPEN=settings`, `settings:<n>` or `palette` opens one at startup. In test mode the file
dialogs and autostart are skipped.

## Embedded in Ethereon

`etherm --embed <hwnd>` is a host process (one per Ethereon) with no window of its own. Ethereon
talks to it over stdin / stdout, one JSON object per line; nothing else is printed on stdout. Each
**pane** is a `WS_CHILD | WS_CLIPSIBLINGS` window of an Ethereon window (another process: legal
Win32) with one session and no title bar, tabs or frame. Everything else is a normal Etherm tab:
renderer, ConPTY, `etherm.toml` with live reload, highlighting, search, hints, links, Sixel, the
settings drawer (Ctrl+,) and the palette, drawn inside the pane. Inside the pane the grid keeps
Etherm's own padding (`window.padding_*`); margin, border and bar are Ethereon's.

Rects are physical pixels in client coordinates of the pane's parent window, `[x, y, w, h]`;
fractions are accepted and each edge is rounded (two panes that touch keep touching).

Ethereon → Etherm (stdin):

| op | fields | |
|---|---|---|
| `open` | `id`, `shell` (powershell, cmd, wsl, gitbash; pwsh / null = Etherm's default profile; or any Etherm profile id), `cwd` (or null), `rect`, `visible` (default true), `focus` (default false), `parent` (HWND as a number; default the `--embed` one), `settings` (default false) | new pane. With `settings`, a settings pane: like `etherm --settings`, Settings open from the first frame with Sample on and no cover; closing Settings (Esc, ×, Ctrl+,) hides the pane and sends `exit {code: 0}`, so Ethereon closes the tab. Unsaved changes are saved on `close` too |
| `bounds` | `id`, `rect` | move / resize (several in one batch: only the last counts) |
| `visible` | `id`, `visible` | show / hide (hidden panes keep reading but do not draw) |
| `holes` | `id`, `rects` (parent client coordinates) | cut those rects out of the pane with `SetWindowRgn` so Ethereon's overlays show; `[]` = whole pane |
| `focus` | `id` | keyboard focus (`SetFocus`), only while the parent window is the active one. A hidden pane takes it when it is shown, unless another `focus`, a `blur`, hiding or closing it comes first |
| `blur` | | Ethereon took the focus: panes draw an unfocused cursor (except the one that has the keyboard focus again when it arrives; each pane also checks its focus every 250 ms and on each key). A hidden pane waiting for focus stops waiting |
| `input` | `id`, `text` | text to the shell, as is |
| `keys` | `chords` | Ethereon's shortcuts: forwarded as `key` instead of handled |
| `close` | `id` | kill the session, destroy the pane |
| `reparent` | `id`, `parent`, `rect`, `visible` (default true) | move the pane to another Ethereon window with its session, scrollback and atlas; holes are reset; answers `ready` again |
| `detach` | `pipe`, `owner` | Ethereon is about to update: create `\\.\pipe\<pipe>.ops` (ops in) and `<pipe>.ev` (events out), answer `detached {pipe, pid}`, and from then on losing stdin/stdout does not close the host |
| `attach` | | the update failed: back to stdin only |
| `quit` | | close everything and exit (stdin EOF too, unless detached) |

Etherm → Ethereon (stdout): `hello {version}`, `ready {id, hwnd}` (pane created and drawn once,
also after `reparent`), `title {id, title}` (OSC 0/2, only when it changes), `cwd {id, path}`
(OSC 7 / 9;9), `focus {id}` (the pane got focus by a click or Windows restoring it; not after a
`focus` op), `key {id, chord}`, `bell {id}`, `exit {id, code}` (signed, like `%errorlevel%`; the
pane stays with a message until `close`), `error {id?, message}`, `detached {pipe, pid}`,
`panes {panes: [{id, cwd?, title?, exited?}]}` (after `hello`, to the Ethereon that connected
through the pipes).

**Updates without cutting the shells** (`src/detach.rs`): before installing, Ethereon sends
`detach`; the installer closes Ethereon, the pane windows go with it and the sessions keep running
(Claude Code and anything else inside). The updated Ethereon connects to both pipes (only a process
whose image is `owner` is accepted; it checks the server pid), gets `hello` and `panes`, and puts
each pane back in its tab with `reparent`. From then on the pipes are the host's stdin/stdout. If
nobody connects within 30 minutes the host quits. New panes open in a new host (the installed
version); the old one quits when its last pane closes. Test: `cargo run -p etherm --example
detachtest -- <folder>`.

Chords use Ethereon's format (`Ctrl+Shift+T`, `Ctrl+,`, `Ctrl+=`, `Ctrl+Tab`, `Win+…`) or
Etherm's (`ctrl+shift+t`, `ctrl+comma`), case-insensitive and exact (Ctrl+T is not Ctrl+Shift+T).
`key` sends back the string as given, except `…+Arrows` (any arrow), which comes back with the
arrow pressed (`Ctrl+Shift+ArrowRight`). A digit or `-` `.` `/` matches the main and the numpad
key. AltGr combinations and keys typed while Settings is recording a shortcut are never forwarded.
Alt+F4 reaches Ethereon's window.

If an Ethereon window is destroyed with panes inside, Windows destroys the pane windows but the
host keeps their sessions (orphans) until `reparent` (a new pane window, a new `hwnd` in `ready`)
or `close`. Sessions report to the host's message-only window, not to the pane window, so nothing
is lost meanwhile.

All panes share one Direct3D device (created when the host starts, on the graphics card unless
`[startup] gpu = "warp"`) and the glyph atlas of panes with the same font and scale. A pane
never comes to the front or activates anything: focus only with `SetFocus` on `focus` or a click,
and `focus` does nothing unless Ethereon's window is the active window of the input queue the panes
share with it (`SetFocus` would activate it otherwise).
Panes present without waiting for vblank (DWM still composes once per refresh), so several panes
drawing in the same tick do not wait for each other. DPI follows the parent window: checked on
every `bounds` (before moving the pane, so the grid reflows once), `reparent` and every 250 ms.

Test without Ethereon (two plain test windows at the bottom of the z-order, captures with
`PrintWindow` as PNG and an event log in the folder):

```
cargo build -p etherm --release
cargo run -p etherm --example embedtest -- <folder> target\release\etherm.exe
```

Numbers (December 2026, release, the user's desktop): `open` → `ready` with the host running,
median 14 ms (10 panes, 13–16 ms); the first pane right after starting the host 200–220 ms (it
waits for the graphics card's device); `reparent` → `ready` 7–9 ms, also for an orphan.

## How it works

| File | What it does |
|---|---|
| `main.rs` | Window (frameless, hit-testing), message loop, tabs, mouse, zoom, timers, applying a reloaded config (`App::apply`) |
| `embed.rs` | `--embed`: the host, its protocol, panes as child windows of Ethereon, holes, forwarded keys, reparent and orphans |
| `keys.rs` | Shortcuts: `Action`, the default keymap and running an action |
| `search.rs`, `select.rs`, `paste.rs`, `bell.rs` | Search bar (literal or regex), mouse selection and copy, paste and its warnings, the bell and output events (triggers, long commands) |
| `dragdrop.rs` | Drag and drop: each window's OLE drop target, what is dragged (files, text, links), the shell in front (from the process tree) and how each shell quotes a path |
| `links.rs` | Links under the mouse: OSC 8, URLs, link rules and paths; opening them safely |
| `hints.rs` | Hints mode (patterns, labels) and the modal layer: hints and a paste waiting for Enter |
| `chrome.rs` | Title bar, tabs and the terminal panel: layout, colors, drawing (as quads) and what is under the mouse |
| `session.rs` | One tab: its shell, emulation, view state and folder name |
| `pty.rs` | Shell resolution, ConPTY, reader / writer / exit threads |
| `emu.rs` | `alacritty_terminal` plus what it does not do: Sixel (as private-use cells in the grid), OSC 7 / 9;9, OSC 133 marks and command timings, triggers, DA1 |
| `marks.rs` | Prompt marks in the window: margin lines, scrollbar marks, jump to prompt, select a command's output |
| `tabdrag.rs` | Dragging tabs to reorder them |
| `sixel.rs` | Sixel decoder |
| `view.rs` | Grid -> GPU cells: colors, glyphs, selection, cursor |
| `overlay.rs` | What goes on top of the cells: highlighting, search matches, link underline, hint labels, command timings, search / hints / paste bars, HUD, config notice |
| `glyphs.rs` | Box drawing, block elements and shades drawn by hand, with xterm's definitions |
| `render.rs` | Direct3D 11 + DirectWrite: embedded fonts, glyph atlas, one pixel shader for the whole window |
| `ui.rs` | The second pass: rounded rectangles plus an atlas of the bar's texts and icons |
| `highlight.rs` | Output highlighting: Ethereon's rules (`highlight.ts`) by group and profile, plus the user's |
| `input.rs` | Keys and mouse -> VT sequences |
| `config/` | `etherm.toml`: the registry of settings (`schema.rs`, one file per area in `sections/`), reading and surgical writing (`file.rs`), the same settings as JSON (`json.rs`: `etherm.json`, its schema, copy and paste), presets (`presets.rs`: modern, athanor's, Ethereon's Neovim terminal, the old athanor look, Dark+) and color schemes (`schemes.rs`, `schemes_gen.rs` from `scripts/gen-schemes.py`) |
| `shell/` | What Etherm hands PowerShell: `etherm.ps1` from `[psreadline]` (`psreadline.rs`, `recipes.rs`), the oh-my-posh copy and its preview (`prompt.rs`), the profile block (`hook.rs`), the settings sample (`sample.rs`) and the reapply chord (`mod.rs`); the PowerShell parts are in `apps/etherm/shell/` |
| `cover/` | The cover (see [Cover](#cover)): athanor's, native (`athanor.rs`, a port of `~/.config/athanor/splash.ps1` that produces the same VT bytes); the configurable one (`fetch.rs`: presets, layout, boxes and trees) with its info lines (`info.rs`); live images (`live.rs`); image styles (`style.rs`); files and video (`media.rs`: WIC and Media Foundation); generated animations (`gen.rs`); designs (`design.rs`: the JSON; `anim.rs`: their image shaders; `overlay.rs`: the shaders over the terminal; `audio.rs`: what they hear; `fx.rs`: what both share; `check.rs`: `--check-design`); the settings' preview, which restyles the image without restarting it (`preview.rs`) |
| `sysinfo.rs` | The cover's system data with direct Win32 calls (registry, memory, disk, uptime, the shell's file version) |

With PowerShell and a cover, Etherm builds the cover on a thread while the window is created
(about 3 ms in a debug build: 1 ms of system data, 1 ms of files, 0.5 ms to render), feeds it into the
grid before starting the shell and leaves the cursor below the engraving; ConPTY inherits that position
(`PSEUDOCONSOLE_INHERIT_CURSOR`, which `portable-pty` already passes). The profile skips its own
`Clear-Host` and greeting under `TERM_PROGRAM=Etherm`; `theme` still redraws it with `splash.ps1`. Both
share `splash-seen.txt`, so the engravings keep cycling as a playlist (a resident Etherm keeps the engraving it
picked when it redraws the cover every minute). A shell with no
folder of its own starts in `$HOME`; `[startup] start_dir = "desktop-if-home"` makes it `~\Desktop`.

`[startup] cover = "off"` (Settings → Startup & hotkey → Cover) leaves it out: the prompt starts at
the top. `[startup] load_time = true` ("Startup time") makes PowerShell tabs print, before the first
prompt and in gray, `Loading PowerShell and profiles took 640ms (720ms in total).`, like PowerShell's
own message (which `-NoLogo` hides): the first number counts from the shell process's start, the
second from Etherm's (the first tab), the tab's request (new tabs) or Ethereon's (its panes). It runs
as `-NoExit -Command` after the profile, so it needs no profile block; a profile whose command line
already runs something (`-Command`, `-File`) is left alone.

Each distinct glyph is drawn once with Direct2D into an atlas texture. Each frame uploads the grid as an
array of 20-byte cells and a single full-screen pixel shader paints everything, so a frame costs the same
whatever is on screen (0.3 ms on the user's PC). The reader thread parses at full speed; the window draws
at most once per monitor refresh while output streams (a high-resolution waitable timer), and a lone
keystroke echo is drawn immediately.

`build.rs` embeds the icon and manifest and copies Windows Terminal's ConPTY (`conpty.dll`,
`OpenConsole.exe`, from `apps/ethereon/src-tauri/conpty`) next to the exe: Windows' own ConPTY drops Sixel.

## Debugging

`ETHERM_TRACE=file` saves everything the shell sends, byte for byte.

`ETHERM_TEST=1` is for automated tests: the window appears without being activated, at the bottom of the
z-order, and errors go to stderr instead of a dialog, so it never takes focus or covers anything. It also leaves
the engraving playlist (`splash-seen.txt`) alone, in Etherm and in `splash.ps1`. Capture
it with `PrintWindow(hwnd, PW_RENDERFULLCONTENT)`, which works for covered windows.
`WM_TEST` (`WM_APP + 20`) with `wParam = 8` simulates a drop without the mouse: it reads the file named
by `ETHERM_TEST_DROP` (lines `file:<path>` or `text:<text>`), builds the same data object Explorer drags
(the folder's, through `BHID_DataObject`) and calls the window's registered drop target (`lParam`: 0
enter and drop, 1 enter only, 2 leave).

## Startup (December 2026, release, medians)

On the user's desktop (i5-12600KF, RTX 5070, 143 Hz, the real profile), from `CreateProcess` or
from the hotkey message:

| | First frame | Cover on screen | Prompt on screen | Prompt + key echoed |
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
3. The cover, the prompt, `theme umber` and back (Etherm should reload by itself).
4. Selection, copy/paste, right click, Ctrl click on a link, Ctrl Shift F search, zoom.
5. `etherm bash`, `etherm wsl` with `vim` / `htop` (mouse, alternate screen, resizing).
6. `etherm --resident`, then Ctrl+Alt+T from anywhere (a new window each time); Ctrl+Up / Ctrl+Down between prompts.
7. Anything that looks different from Windows Terminal.

Known gaps: splits, the agent's terminals from Ethereon (SSH hosts from the vault),
IME composition window position, accessibility (UI Automation), SGR 21 (double underline in xterm; `alacritty_terminal` ignores
it), the shell-integration marks need the shell to send OSC 133 (oh-my-posh does; plain cmd and bash
without a prompt hook don't). Inherited from
Windows Terminal's ConPTY (needed for Sixel): Python 3.12's REPL overwrites a line at the bottom row,
the same as in Windows Terminal and Ethereon.
