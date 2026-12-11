# Etherm settings: plan

Temporary brief for the "customize everything from inside Etherm" work (branch `etherm-settings`).
Delete this file when the work is merged; what survives goes into `apps/etherm/README.md`,
`docs/PLAN.md` (stage 7 and the decisions table) and the header comments of the new modules.

The request: since Etherm has no oh-my-posh-like layer of its own, everything should be configurable
from inside Etherm, with the change visible in the tab while you make it: font, colors, extras on or
off, highlighting, the prompt, PSReadLine. As complete as possible, taking the aesthetic and useful
parts of the popular terminals. Two earlier requirements stay hard constraints:

1. **Today's look is the default, pixel for pixel.** With no config file, or with a config that only
   holds defaults, Etherm looks and behaves exactly like `etherm-v0.3.0`. Every new extra defaults to
   off.
2. **Startup does not regress.** Normal start 58 ms to the first frame, spare 22 ms, hotkey 3.4 ms
   (`docs/etherm-perf.md`). Loading the config is either off the critical path or about free (budget
   below).

## 1. Survey: what to take

| Terminal / tool | Worth taking | Skipped, and why |
|---|---|---|
| Windows Terminal | Settings UI with live color-scheme preview; settings search (1.25 preview: settings, schemes, profiles, actions); profiles per shell with per-profile overrides; JSON only stores what differs from defaults (`defaults.json` layering); `useAcrylic`/`opacity`/Mica; quake mode (`_quake` window); `experimental.pixelShaderPath` (HLSL post-process, retro effect); `adjustIndistinguishableColors`; `wordDelimiters`; multi-line / large paste warnings; `unfocusedAppearance`; `sendInput` actions (the user's Shift+Enter) | XAML settings UI (we draw natively); WT JSON as our format (no comments) |
| WezTerm | `hyperlink_rules` (regex → URL template); Quick Select (labels over URLs/hashes/IPs, type to copy); launcher menu; `window_background_opacity` + `win32_system_backdrop`; command palette | Lua config: needs an interpreter at startup, cannot be written back by a UI |
| Alacritty | TOML config, live reload, `[hints]` (regex + action + binding), `[[keyboard.bindings]]` with `chars` | Nothing else: it is minimal by design |
| Kitty | Hints kitten (labels nearest-first; actions copy/paste/open/insert); `background_opacity`; `cursor_trail`; quick-access terminal (dropdown) | Kittens as Python scripts; layouts (splits are out of scope here) |
| Ghostty | Plain key=value config with `+show-config --default --docs`; `+list-themes` interactive preview (arrow through themes, applied live); `theme = light:X,dark:Y`; `minimum-contrast`; `font-feature`; `adjust-cell-width/height`; `custom-shader` (stackable GLSL, animated cursor shaders); `background-blur` | GLSL (we are HLSL); its flat format gets awkward for lists (rules, profiles) |
| iTerm2 | Triggers (regex → highlight / notify / badge); badges (watermark text); smart selection (double click takes the whole URL/IP/path); status bar components (cwd, git, CPU, clock, last command duration); "minimum contrast"; per-profile colors | Triggers that run commands or send text (output-driven execution is an injection channel); Python API |
| Warp | Blocks (command + output as a unit, copy output, duration and exit per block); theme picker with live thumbnails | Its own input editor; account/cloud features |
| Tabby, Hyper | Tabby's settings search and per-profile color; Hyper: plugins | Electron; plugin runtimes |
| Rio, Contour | Rio: TOML, retro CRT filter as a preset; Contour: per-profile input modes, "vi mode" | Their renderers |
| Konsole | Profiles with "edit current profile" applying live; per-tab activity/silence monitors | Qt dialogs |
| oh-my-posh, starship | Segment model (blocks left/right, segments with template + colors + style), transient prompt, `oh-my-posh print primary --config` to render a prompt off-line (our preview), palettes keyed by env (`ATHANOR_PALETTE` already) | A native prompt engine (see §5) |
| PSReadLine | `-Colors` per token (19 keys incl. `InlinePrediction`, `ListPrediction`, `ListPredictionSelection`), `PredictionSource`, `PredictionViewStyle`, `EditMode` + `ViModeIndicator`, `BellStyle`, history options, `AddToHistoryHandler`, key handlers (`SamplePSReadLineProfile.ps1` recipes) | Arbitrary script blocks from the UI (only a vetted catalog) |
| VS Code | Settings editor: search over every setting, "modified" bar on changed rows, per-row reset, setting id copy, live apply + auto-save; theme picker that previews on arrow and reverts on Esc | Settings sync |

The common shape of the good ones: **one source of truth (a declarative registry), a plain text file
that only stores differences, a generic settings UI generated from the registry, and previews that
apply instantly and revert on Esc.** That is the design below.

## 2. Features, prioritized

Cost: S < half a day, M 1–2 days, L 3–5 days, for one agent in this codebase. Package: see §8.

### Must

| # | Feature | Seen in | Why for this user | Cost | Pkg |
|---|---|---|---|---|---|
| M1 | Config file `~/.config/etherm/etherm.toml`, registry, live reload (250 ms tick, like the athanor files), errors shown as one message line, `etherm --print-config [--defaults]` dumps a fully commented reference | All; Ghostty `+show-config` | Foundation; hand-editable like athanor's files | L | A |
| M2 | Settings drawer (Ctrl+, and ≡ menu): search across everything, rows generated from the registry, modified marker + per-row and per-section reset, undo, live apply to the current tab, "Sample" preview | WT, VS Code, Konsole | The request itself | L | A |
| M3 | Color schemes: built-in catalog (Ethereon Neovim, Dark+, athanor's palettes live from `palettes.json`, Ethereon's 51 `termschemes.json`), user files in `schemes/`, import WT JSON / iTerm2 `.itermcolors` / base16 YAML / Ghostty / Alacritty; separate light/dark scheme following Windows | WT, Ghostty, iTerm2 | Most visible customization; the importers are ~40 lines each, no deps | M | A |
| M4 | Fonts: family (picker of installed monospace families, each drawn in its own face), fallback list, size, weight / bold weight, line height, cell width, rendering (xterm-like / native), antialias (grayscale / aliased) | All | Needed for the "custom" feel; today hard-coded per preset | M | B |
| M5 | Cursor: shape, blink and rate, color and text color, unfocused style | All | Cheap, visible | S | B |
| M6 | Window: initial cols/rows, panel margin/padding/border/radius (Ethereon's pane), scrollbar (auto/always/never), splash on/off, start folder rule | WT, Ghostty | Today constants in `chrome.rs`/`config.rs` | S | B (visual) / A (startup keys) |
| M7 | Tabs and title bar extras: tab icon per shell (pwsh/bash/wsl/cmd glyphs), close button policy, title source (folder / OSC title / process / template), folder delay (15 s), "New tab" label or icon only, menu button, tab color per profile, activity / bell / running-command / exit-code badges | WT, Konsole, Warp | Tabs already exist; badges reuse OSC 133 state | M | B |
| M8 | Highlighting: groups as toggles (IPs, MACs, URLs, errors, warnings, success, times, paths, prompts, interfaces, systemd, ping, permissions, log levels), Ethereon's "network" profile (switch/router config lines, missing in Etherm), profile per shell, tone → color mapping, user regex rules with fg/bg/bold/italic/underline style and capture group | iTerm2 triggers (highlight part), Ethereon | Sysadmin output is the daily work; today rules are hard-coded | M | C |
| M9 | Keybindings: every action rebindable, `send` text actions (WT `sendInput`), unbind; recorder in the UI with conflict detection (Etherm actions, the global hotkey, PSReadLine chords Etherm uses) | All | Today the table is code | M | A |
| M10 | Profiles: pwsh, powershell, bash, each WSL distro, cmd, custom command lines (incl. plain `ssh alias` using `~/.ssh/config`): command, args, cwd, env, icon, tab color, and per-profile overrides of any appearance/highlight key; default profile; the ≡ menu lists them | WT, iTerm2, Tabby | Git Bash/WSL/sysadmin hosts with their own look | M | A |
| M11 | Global hotkey, spare and autostart in settings (folds the existing `~/.config/etherm/hotkey` file in; that file keeps working when the key is absent) | — | Today a separate file + CLI flags | S | A |
| M12 | PSReadLine page: colors per token (following the scheme by default), prediction source/view, edit mode + Vi indicator, bell, history options, a vetted catalog of key-handler recipes; written to a generated `etherm.ps1` that the profile dot-sources under Etherm; applied live to idle tabs | PSReadLine | "Like PSReadLine" in the request | M | D |
| M13 | Command palette (Ctrl+Shift+P): fuzzy over actions, settings ("font size 12"), schemes, fonts, profiles; arrowing through schemes/fonts applies live, Enter keeps, Esc reverts | WT, VS Code, Ghostty `+list-themes`, WezTerm | Fastest way to try 50 schemes | M | A |

### Should

| # | Feature | Seen in | Why | Cost | Pkg |
|---|---|---|---|---|---|
| S1 | Hints / quick select (Ctrl+Shift+Space): labels over URLs, paths, IPs, MACs, hashes, UUIDs, numbers on screen (nearest to the cursor get the shortest labels); type the label to copy, Shift to paste into the prompt, Ctrl to open; user patterns | Kitty, WezTerm, Alacritty | Copying an IP from `ping`/`ip a` without the mouse | M | C |
| S2 | Hyperlink rules (regex → URL template, e.g. `INC\d+` → ticket URL) and `path:line:col` opened in the configured editor | WezTerm, iTerm2 | Cheap, extends existing links | S | C |
| S3 | Selection and paste: word delimiters, smart selection (double click takes the whole IP/URL/path), copy on select, trim trailing spaces, right-click behavior, paste warnings (multi-line, large), paste sanitizer (control characters, `ESC[201~`) | WT, iTerm2 | Daily friction and paste-injection safety | S | C |
| S4 | Minimum contrast, bold-is-bright as an option (on today), faint intensity | Ghostty, iTerm2, WT | Lets any scheme + highlighting stay readable | S | B |
| S5 | Background opacity with Acrylic / Mica / Mica Alt (DirectComposition swap chain, premultiplied alpha) | WT, WezTerm, Ghostty | Ethereon already has the frosted look; the user likes it there | M | B |
| S6 | Prompt editor over oh-my-posh: blocks, segments (catalog incl. kubectl, az, aws, docker, os, shell, admin, sysinfo), template, colors from the athanor palette names or the scheme, style, transient prompt, newline before prompt; preview by `oh-my-posh print`; writes `etherm.omp.json`, athanor untouched | oh-my-posh, starship | "Like oh-my-posh" in the request | L | D |
| S7 | Hotkey mode "toggle" (quake/dropdown: same window slides from the top edge of the monitor under the mouse, hides on second press or focus loss) next to today's "new window" | WT, iTerm2, Kitty | Natural on top of the spare | M | A |
| S8 | Command status: running spinner in the tab, exit badge, duration shown when hovering a prompt mark, flash the taskbar button when a command over N seconds ends in a background tab/window | Warp, iTerm2, WezTerm | OSC 133 is already parsed | S | B (badges) + C (timings) |
| S9 | Bell: flash (today), sound, taskbar flash, tab badge, none (several at once) | All | Today fixed flash | S | C |
| S10 | Font features per glyph (`zero`, `ss01`–`ss20`, `cv01`–`cv99`) listed from the font's GSUB table with a sample per feature | Ghostty, WT | Works with the per-cell atlas (unlike ligatures) | S | B |

### Could

| # | Feature | Seen in | Cost | Pkg |
|---|---|---|---|---|
| C1 | Post-process HLSL shader file (WT-compatible `pixelShaderPath` signature) with a "retro CRT" preset | WT, Ghostty, Rio | M | B |
| C2 | Background image (path, opacity, fit) | WT, iTerm2 | M | B |
| C3 | Triggers: regex on new output → highlight line, notify (toast/taskbar), bell, badge. Never run commands or send input | iTerm2 | M | C |
| C4 | Title bar status items left of the window buttons: clock, last command duration and exit, cwd, CPU/RAM (from `sysinfo.rs`) | iTerm2 status bar | S | B |
| C5 | Badge watermark per profile (e.g. "PROD" on a profile whose command is `ssh prod-…`) | iTerm2 | S | B |
| C6 | Unfocused window dimming | WT | S | B |
| C7 | Smooth cursor movement / short cursor trail | Kitty, Ghostty shaders, Neovide | S | B |
| C8 | Search options: regex, case (smart), highlight all matches | WT, VS Code | S | C |
| C9 | Import Windows Terminal profiles and schemes in one go | — | S | A |
| C10 | "Hold to compare": while a key is held the window shows the look from before the settings opened | photo editors | S | A |

### Won't (decided)

| What | Why |
|---|---|
| Ligatures | The renderer draws one glyph per cell from an atlas (refterm); ligatures need shaping across cells and break the 0.3 ms frame. Font features that substitute single glyphs (S10) are fine |
| Lua / any scripting in the config | Interpreter at startup; the UI could not write it back |
| WebView or egui/imgui settings | Startup and memory; would not match the chrome; a second text stack |
| Remembering manual window sizes | The user prefers automatic sizes (cols/rows from config, like today) |
| SSH hosts from Ethereon's vault in Etherm profiles | The vault never leaves Ethereon; `ssh alias` profiles only use the user's own `~/.ssh/config` |
| Splits / panes | Separate stage (`docs/PLAN.md`), not settings |

## 3. Config file

### Format: TOML

| Option | Verdict |
|---|---|
| **TOML** (Alacritty, Rio, Helix, starship) | **Chosen.** Comments, tables for sections, arrays of tables for lists (rules, profiles), readable diff. `toml` (serde) parses a few KB in well under 0.3 ms; `toml_edit` writes back preserving the user's comments, order and unknown keys. Both pure Rust, ~300 KB of binary |
| JSON (WT) | No comments; noisy to hand-edit; would match `palettes.json` but that is athanor's file, not ours |
| key=value (Ghostty) | Lovely for flat keys, poor for lists of rules/profiles/bindings |
| Lua (WezTerm) | See Won't |

Rules:

- **Only differences are stored.** The UI writes a key only when it differs from the default and
  "reset" deletes it (WT's layering, VS Code). Future default changes reach the user.
- **Writes are surgical** (`toml_edit`): changing `font.size` touches one line; comments survive.
- **Precedence**: built-in default < preset (§3.3) < `etherm.toml` < `[profile.<name>]` override for
  that tab < the settings draft (unsaved preview) < test env (`ETHERM_STYLE`, `ETHERM_HOTKEY`,
  `ETHERM_DPI` with `ETHERM_TEST=1`).
- **Invalid file**: keep the last good config, show one message line naming `etherm.toml:line:col`
  and the problem (same channel as the hotkey message). An unknown key is a warning, not an error.
- `ETHERM_CONFIG_DIR` overrides the folder (tests must never touch the user's real one).

### Files

```
~/.config/etherm/
  etherm.toml          the config (hand-editable; the UI edits it in place)
  schemes/*.toml       user color schemes (imported or hand-written); the file name is the id
  hotkey               legacy, still read when [hotkey].combo is absent; folded in on first save
  shell/etherm.ps1     GENERATED: PSReadLine options for the profile hook (§5). Header says so
  shell/etherm.omp.json  prompt copy, only when [prompt].engine = "custom" (§5)
~/.config/athanor/     read only, as today (theme, palette, palettes.json)
```

### 3.1 Schema with defaults

Every key is optional; the values shown are the defaults that reproduce `etherm-v0.3.0`. `auto`
means "the preset decides" (§3.3).

```toml
[appearance]
preset = "auto"            # auto | ethereon | athanor-pxplus | dark-plus | none
scheme = "auto"            # scheme id: built-in, "athanor:<palette>", or schemes/<id>.toml
scheme_light = ""          # if set: used while Windows apps are in light mode (Ghostty light:/dark:)
minimum_contrast = 1.0     # 1 = off; 4.5 = WCAG AA
bold_is_bright = true      # today: bold on the 8 basic colors uses the bright one (like WT)
faint_mix = 0.34           # SGR 2 text mixed toward the background (view.rs today)

[font]
family = "auto"            # preset: "JetBrains Mono" (embedded)
fallback = "auto"          # preset: ["Symbols Nerd Font Mono", "Consolas"]
size = "auto"              # points; preset: 10.5 (= 14 CSS px). Ctrl +/-/0 zoom on top of it
weight = 400
bold_weight = 700
italic = "font"            # font | synthetic | none
line_height = 1.0          # multiplies the measured cell height
cell_width = 1.0           # multiplies the measured advance
features = []              # e.g. ["zero", "ss02"]; single-glyph substitutions only
render = "auto"            # xterm (Chromium-like metrics, Skia text gamma, hand-drawn box/blocks) | native
antialias = "auto"         # grayscale | aliased

[cursor]
shape = "block"            # block | bar | underline | hollow  (apps can still change it, DECSCUSR)
blink = true
blink_ms = 530
color = "scheme"           # "scheme" or a color (see Colors below)
text_color = "background"
unfocused = "hollow"       # hollow | same | hidden

[window]
cols = "auto"              # preset: 185
rows = "auto"              # preset: 44
margin = 12                # CSS px around the terminal panel (.pane padding)
padding = [10, 4, 4, 12]   # CSS px inside the panel: top right bottom left (.term padding)
border = true              # the panel's 1 px border
radius = 6
scrollbar = "auto"         # auto (while scrolling) | always | never
opacity = 1.0              # < 1 needs a backdrop to look right
backdrop = "none"          # none | acrylic | mica | mica-alt
background_image = ""      # could (C2)
unfocused_dim = 0.0        # could (C6)

[tabs]
icon = "terminal"          # terminal (today) | shell (per-shell glyph) | none
close_button = "auto"      # auto (today: always; slim tabs only active/hover) | hover | active | never
title = "folder"           # folder | osc | process | template
title_template = "{folder}"   # {folder} {process} {osc} {profile} {exit}
folder_delay_s = 15
max_width = 240
new_tab_label = true       # false: only the + icon
menu_button = true
badge_activity = false
badge_bell = false
badge_running = false
badge_exit = false

[titlebar]
items = []                 # could (C4): "clock", "duration", "exit", "cwd", "cpu", "mem"

[terminal]
scrollback = 10000
wheel_lines = 3            # per notch (main.rs: 120 = one notch = 3 lines)
osc52 = "write"            # write | off   (read is never offered)
bell = ["flash"]           # any of: flash, sound, taskbar, tab; [] = none
long_command_s = 0         # S8: >0 flashes the taskbar when a command that long ends unseen

[selection]
copy_on_select = false
trim_trailing = true       # today's copy behavior (alacritty's selection_to_string); C keeps it
word_delimiters = ",│`|:\"' ()[]{}<>\t"   # alacritty_terminal's default semantic_escape_chars (today)
smart = false              # S3: double click grabs whole URL / IP / path / MAC
right_click = "copy-or-paste"   # copy-or-paste (today) | paste | none

[paste]
warn_multiline = false
warn_bytes = 0             # 0 = off
sanitize = true            # drop ESC and other C0 except \t \r \n inside bracketed paste

[highlight]
enabled = true
profile = "auto"           # auto (by shell: pwsh/cmd -> windows, bash/wsl -> linux) | windows | linux | network | list
[highlight.groups]         # all built-in groups on, as today
prompt = true; error = true; warning = true; success = true; ip = true; mac = true; url = true
time = true; path = true; ping = true; iface = true; systemd = true; perms = true; loglevel = true
netconfig = false          # Ethereon's network profile lines; on automatically in profile = "network"
[highlight.tones]          # tone -> color; "auto" = today's mapping in view.rs:
# red/green/yellow/blue/magenta/cyan = bright ANSI (9..14) on a dark background, normal (1..6) on a
# light one; dim = ansi:8
red = "auto"; green = "auto"; yellow = "auto"; blue = "auto"; magenta = "auto"; cyan = "auto"; dim = "auto"
# [[highlight.rule]]       # user rules, evaluated before built-ins
# regex = '\bprod-[\w-]+\b'
# fg = "ansi:11"; bg = ""; bold = true; italic = false; underline = "none"   # none|single|double|curl|dotted|dashed
# group = 0; case = "smart"; shells = []   # [] = all

[links]
enabled = true
modifier = "ctrl"
# [[links.rule]]
# regex = '\b(INC\d{7})\b'
# url = "https://servicedesk.example/incident/$1"
editor = ""                # e.g. 'code -g "{path}:{line}:{col}"'; empty: path links open Explorer

[hints]
key = "ctrl+shift+space"
alphabet = "asdfghjklqwertyuiopzxcvbnm"
patterns = ["url", "path", "ip", "mac", "hash", "uuid", "number"]
# [[hints.pattern]] name = "k8s pod"; regex = '\b[a-z0-9-]+-[a-z0-9]{8,10}-[a-z0-9]{5}\b'

[search]
case = "smart"
regex = true
highlight_all = false

[keys]                     # only differences; "none" unbinds
# "ctrl+shift+t" = "new_tab"
# "shift+enter" = { send = "\u001b\r" }      # today's built-in default
# "ctrl+w" = "close_tab"

[hotkey]
combo = "Ctrl+Alt+T"       # "off" disables; ETHERM_HOTKEY overrides
mode = "new-window"        # new-window (today) | toggle (S7)
toggle_height = 0.45       # fraction of the monitor, toggle mode
autostart = false          # mirrors HKCU Run "Etherm"; the UI writes the registry, not just this key

[startup]
splash = "auto"            # auto (athanor splash for PowerShell, as today) | off
start_dir = "desktop-if-home"   # desktop-if-home (today) | home | inherit | a path
gpu = "auto"               # auto (WARP first frames, then GPU) | gpu | warp

[profiles]
default = "pwsh"
# [profile.pwsh]       command = "pwsh"         (built-ins exist without being written)
# [profile.ubuntu]     command = "wsl -d Ubuntu-24.04 --cd ~"; icon = "linux"; tab_color = "ansi:3"
# [profile.ubuntu.appearance] scheme = "Kanagawa Wave"        # any section can be overridden
# [profile.lab]        command = "ssh lab"; badge = "LAB"     # ~/.ssh/config alias, no secrets here

[prompt]                   # §5
engine = "athanor"         # athanor (the user's oh-my-posh theme, untouched) | custom (etherm.omp.json)

[psreadline]               # §5; nothing written => profile behaves exactly as today
# prediction_source = "HistoryAndPlugin"; prediction_view = "InlineView"; edit_mode = "Windows"
# [psreadline.colors]  Command = "fg"; Parameter = "ansi:7"; String = "ansi:10"; ...
# recipes = ["smart-quotes", "history-prefix-search"]
```

**Colors** anywhere accept `#rrggbb`, `#rrggbbaa` where alpha makes sense, or a reference that
follows the scheme: `fg`, `bg`, `cursor`, `selection`, `dim`, `accent`, `ansi:0`…`ansi:15`. References
keep highlights, PSReadLine and badges coherent when the scheme changes.

### 3.2 Schemes

```toml
# ~/.config/etherm/schemes/<id>.toml
name = "Kanagawa Wave"
light = false
background = "#1F1F28"; foreground = "#DCD7BA"; cursor = "#C8C093"; cursor_text = "#1F1F28"
selection = "#2D4F67"; selection_text = ""      # "" = keep the text color (today)
dim = "#727169"                                   # Etherm's secondary text (marks, scrollbar, search, HUD)
accent = "#7E9CD8"                                # Etherm's accent (tab icon, focused controls)
ansi = ["#16161D", "#C34043", …16 colors]
# [chrome] bar = "…"; panel = "…"; line = "…"     # optional; default derives from bg/fg as chrome::Colors does
```

Built-in catalog (no file, compiled in, zero parse at startup):

| Id | Source |
|---|---|
| `ethereon-neovim` | today's default (`config::neovim()`); `selection = #4C4C4C` as computed there |
| `dark-plus` | today's illusi0n / no-athanor scheme |
| `athanor:srcery`, `athanor:umber`, `athanor:cinnabar`, `athanor:vellum`, `athanor:orpiment` | read live from `~/.config/athanor/palettes.json` (cursor = `active`, selection = `dim`, as today), so `theme umber` keeps working |
| 51 schemes of Ethereon's `apps/desktop/scripts/termschemes.json` (Termius set, Kanagawa, Rosé Pine, Everforest, Catppuccin ×4, Tokyo Night ×3, Gruvbox, Nord, Dracula, Solarized, One Half, GitHub, Campbell, Nightfox, …) | generated into `src/config/schemes_gen.rs` by `apps/etherm/scripts/gen-schemes.py` (same source list, so Ethereon and Etherm match) |

Importers (`config/import.rs`, M3), each a pure function `&str -> Result<Scheme>` with fixtures:
WT `schemes[]` JSON (serde_json, already a dep), iTerm2 `.itermcolors` plist (tiny XML scan, float
components), base16/base24 YAML (line scan of `baseXX: "hex"`), Ghostty theme (`palette = N=#hex`,
`background =`), Alacritty TOML `[colors.*]`. The UI offers "Import scheme…" (file dialog) and
drag-and-drop of a file onto the window while settings are open.

### 3.3 Presets: how `auto` keeps today's look

`preset = "auto"` reproduces `config::load()` exactly: athanor theme → `ethereon`; athanor with
`ETHERM_STYLE=athanor` → `athanor-pxplus`; illusi0n or no athanor files → `dark-plus`.

| Key | ethereon | athanor-pxplus | dark-plus |
|---|---|---|---|
| scheme | `ethereon-neovim` | `athanor:<palette>` | `dark-plus` |
| font.family / fallback | JetBrains Mono / Symbols Nerd Font Mono, Consolas | PxPlus IBM VGA 8x16 / Hack Nerd Font Mono | Hack Nerd Font Mono / Cascadia Mono, Consolas |
| font.size | 10.5 | 12 | 12 |
| font.render / antialias | xterm / grayscale | native / aliased | native / grayscale |
| window.cols × rows | 185 × 44 | 164 × 46 | 130 × 39 |

Any explicit key wins over the preset. `preset = "none"` means "no preset": unset keys take the
ethereon values. The athanor `stamp()` files stay watched only while something depends on them
(`auto` preset or an `athanor:*` scheme).

## 4. Settings UI

### 4.1 Approach

**A drawer on the right of the window, drawn natively with the existing second pass (rounded quads +
the UI text atlas), over the live terminal.** The terminal on the left *is* the preview: every change
applies to the window as you make it. A segmented control at the top switches the grid between
**This tab** and **Sample**.

Why not the alternatives:

| Alternative | Why not |
|---|---|
| A "Settings" tab like WT | Hides the tab you want to see changing; the user asked to see it in the tab |
| Cells (a TUI drawn in the grid, like the search bar and HUD) | Its own text would resize and re-color while you change font and scheme; the slider would move under the mouse |
| A separate window / process | Startup, focus handling, two renderers |

### 4.2 Layout

```
┌ ≡  [~/Desktop ×] [+ New tab]                                        ─ □ × ┐
│ ┌──────────── terminal (live preview) ────────────┐┌ Settings ─────────── × ┐
│ │ @ martin:~/Desktop on  main ❯ ls               ││ [ search settings…    ]│
│ │ …                                               ││ (This tab | Sample)    │
│ │                                                 ││ Appearance │ Scheme  ▾ │
│ │                                                 ││ Font       │ Kanagawa… │
│ │                                                 ││ Cursor     │▌Minimum   │
│ │                                                 ││ Window     │ contrast ─●── 3.0
│ │                                                 ││ Tabs       │ …         │
│ │                                                 ││ Highlight  │           │
│ │                                                 ││ …          │           │
│ │                                                 ││ 3 changed · Undo · Open etherm.toml │
│ └─────────────────────────────────────────────────┘└────────────────────────┘
```

- Drawer: 520 CSS px wide (rail 136 + content 384), full height under the bar, `--float` look
  (Ethereon's sidebar color over bg at 97 %), 1 px left border in `line`, no shadow (DESIGN.md §6).
  Below 1100 CSS px of window width it covers the whole terminal panel (the Sample still renders
  behind a translucent strip at the top). The terminal grid is **not** resized when the drawer opens
  (no reflow, no SIGWINCH to vim); it is just covered on the right.
- Rail (sections): Appearance, Font, Cursor, Window, Tabs & title bar, Highlighting, Links & hints,
  Selection & paste, Bell & notifications, Keys, Profiles, Startup & hotkey, Prompt, PSReadLine,
  Advanced. Each shows a dot when it has changed keys.
- Rows: 32 px, label in `text` (13.5 px regular), control right-aligned. The focused row expands to
  show its help (12 px `text-3`) and its key (`font.size`, mono, dim, click copies it). Changed rows
  carry a 2 px accent bar on the left and a reset icon on hover (VS Code).
- Section header: title, "N changed", "Reset section".
- Footer: "N changed · Undo · Revert all · Open etherm.toml · Reveal folder".
- Type: JetBrains Mono embedded, regular for body and bold for headings (the bar uses bold today);
  sizes from DESIGN.md (13.5 text, 11.5 uppercase section labels, 12.5 mono). All colors derive from
  the *current draft's* scheme through `chrome::Colors`, so the drawer re-themes live too.

### 4.3 Controls (widgets)

| Kind | Draws as | Keyboard | Mouse |
|---|---|---|---|
| Toggle | Ethereon switch | Space | click |
| Choice ≤ 4 | segmented control (Ethereon Seg) | ← → | click |
| Choice > 4 | value + chevron; floating list with check, gray hint, type-to-jump, search box over 7 items (Ethereon Select) | Enter opens, ↑↓, type, Enter, Esc | click, wheel |
| Number / slider | track + thumb + editable value with unit | ← → (Shift ×10), type a number | drag, wheel |
| Color | swatch + hex/ref text; popover: the scheme's 16 + fg/bg/dim/accent swatches as references, hex field, H/S/L sliders (needs a 2-stop gradient fill in `ui.hlsl`) | Enter opens, arrows on swatches | click |
| Font | family name drawn in its own face; picker lists installed monospace families (DirectWrite `IDWriteFont1::IsMonospacedFont`), embedded ones first; arrowing previews live | type to filter | click |
| Font features | toggles with a sample ("0O 1lI {}") rendered with that feature | Space | click |
| Text / regex / path | single-line field: caret, selection, Ctrl A/C/V/X, Ctrl Backspace, Home/End; regex fields validate as you type and show the error under the row | — | click, drag select |
| List editor (rules, profiles, link rules, hint patterns, recipes) | rows with toggle, name, drag handle; Enter expands the item's own fields (same widgets); "+ Add" with templates; for regex rules a **test line** field showing the spans in their colors | ↑↓, Enter, Del, Alt ↑↓ moves | drag to reorder |
| Key recorder | "Ctrl+Shift+T" chips; click/Enter → "Press keys…", captures the next chord (incl. Alt via `WM_SYSKEYDOWN`), shows conflicts in `warn`, Backspace clears, Esc cancels | — | click |

### 4.4 Interaction

- **Open/close**: Ctrl+, , "Settings  Ctrl+," in the ≡ menu, Esc (first closes a popover, then clears
  the search, then closes the drawer). Focus starts in the search field: typing filters immediately.
- **Search**: across label, key, help, choice labels and scheme names; results grouped by section with
  the match highlighted; Enter jumps to the first. Fuzzy (subsequence, like the command palette).
- **Navigation**: ↑↓ rows, Tab/Shift Tab between rail, list and footer, Ctrl+↑↓ sections.
- **Applying and saving** (see Decision 2 in the report): every change applies to the window
  immediately (the draft). Proposed: auto-save to `etherm.toml` 500 ms after the last change (VS Code),
  Ctrl+Z / Ctrl+Y undo/redo inside the drawer for the whole session, "Revert all" returns to the state
  when the drawer opened. Previews that are browsing (arrowing a scheme list, font list, command
  palette) are *not* saved until Enter/click; Esc reverts them.
- **Where changes apply**: the window applies the draft at once; other windows and the spare pick up
  the saved file through the stamp tick (≤ 250 ms). Settings with `NEW_TABS` (profile command lines)
  say "applies to new tabs"; settings with `SHELL` apply to idle PowerShell tabs through the reapply
  chord (§5) and say so.
- **Sample** (Sample mode): a private `Emu` (no pty) fed with a built-in VT sample, sized to the current
  grid, drawn in place of the tab's cells. Contents: the athanor prompt (from `oh-my-posh print` when
  available, else a stored capture), a PSReadLine-colored command line with an inline prediction and a
  ListView block (colors from `[psreadline]`), `ls`-style colored listing, a `git diff` hunk, `ping`
  replies and a timeout, `ERROR/WARN/INFO` log lines, an IP/MAC/URL/path line, a systemd status block,
  the 16 + 256 color strips, bold/italic/faint/underline styles (all 5), box drawing, Nerd icons, a
  selection, a search hit, a hovered link and the cursor. One file `settings/sample.vt`.

### 4.5 The registry (declared once)

All settings live in one table generated by a macro, so the typed `Config`, the TOML defaults, the
UI rows, the search index, `--print-config --defaults` and the apply logic come from one place.
Feature work adds an entry; the UI needs no code unless the widget is new.

```rust
// src/config/sections/appearance.rs (package B owns this file)
settings! {
    section Font "Font" icon Type {
        "font.size" => font.size: Auto<f32> = Auto::Preset,
            Float { min: 5.0, max: 72.0, step: 0.5, unit: "pt" }, apply FONT,
            "Size", "Points. Ctrl + / Ctrl - zoom on top of this; Ctrl 0 goes back to it.";
        "font.line_height" => font.line_height: f32 = 1.0,
            Float { min: 0.8, max: 2.0, step: 0.05, unit: "×" }, apply FONT,
            "Line height", "Multiplies the cell height the font measures.";
    }
}
```

```rust
pub struct Setting {
    pub key: &'static str,          // "font.size": the TOML path and the search id
    pub section: Section,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,                 // Bool | Int{..} | Float{..} | Choice(&[(&str, &str)]) | Color | Font
                                    // | Features | Text{validate} | Regex | Path | Combo | List(&[Setting]) | Map
    pub default: fn() -> Value,
    pub get: fn(&Config) -> Value,
    pub set: fn(&mut Config, Value) -> Result<(), String>,
    pub apply: Apply,               // bit set, see below
    pub since: &'static str,        // etherm version that added it (for the changelog / help)
}
```

`Apply` bits tell `App::apply(old, new)` the cheapest thing to redo; the app ORs the bits of every
changed key and does each step once:

| Bit | Does | Cost |
|---|---|---|
| `PALETTE` | swap the palette in every tab's `Shared`, rebuild chrome colors | one frame |
| `FONT` | `Renderer::set_font`, `fit_grid` | ~5–15 ms (atlas rebuild) |
| `GRID` | `fit_grid` (padding, margins) | resize of the PTYs |
| `CHROME` | rebuild quads only | one frame |
| `HIGHLIGHT` | build `Highlighter` on a thread, swap when ready | 1–5 ms off-thread |
| `KEYS` | rebuild keymap | µs |
| `WINDOW` | backdrop / opacity (swap chain may be recreated) | ~10–30 ms |
| `SHELL` | regenerate `shell/etherm.ps1` (and `etherm.omp.json`), send the reapply chord to idle PowerShell tabs, recycle the spare | file write; chord |
| `NEW_TABS` | nothing now | — |
| `HOTKEY` | re-register the global hotkey (spare or the window holding it) | µs |

### 4.6 Command palette (M13)

Ctrl+Shift+P: a floating box under the bar (Ethereon's dialog style, grows from 95 %, 160 ms; instant
with "reduce animations"), fuzzy list mixing: actions (with their bindings), settings (choosing one
jumps to it in the drawer, or for choices offers the values inline: "Cursor shape: bar"), "Scheme: …"
(every scheme; ↑↓ applies live), "Font: …" (live), profiles ("New tab: Ubuntu"). Enter keeps, Esc
restores the state from before the palette opened.

## 5. Shell side

### 5.1 Prompt: generate oh-my-posh config, no native engine

Decision: **oh-my-posh stays the engine.** The prompt editor edits a copy of the user's theme.

| | oh-my-posh config (chosen) | Native prompt in Etherm |
|---|---|---|
| Work | Edit JSON the user already understands; segments, git, palettes, transient prompt, OSC 133 (`shell_integration`) for free | Re-implement path/git/status/time/exec time/…, palettes, shell hooks for 4 shells |
| Speed | oh-my-posh's ~0.1 s is already hidden by the profile's cache (`omp-*.txt`) and the spare | Faster in theory, but the prompt is not on Etherm's critical path today |
| Default | `athanor.omp.json` untouched, chosen by default | Different look by construction |

How it works:

- `[prompt] engine = "athanor"` (default): nothing changes, the profile loads `athanor.omp.json`.
- "Customize" in the Prompt page copies the current theme (athanor, with its `palettes` block and
  `ATHANOR_PALETTE` template) to `~/.config/etherm/shell/etherm.omp.json` and sets `engine = "custom"`.
  The editor works on that file as a `serde_json::Value`, so unknown fields and hand edits survive.
- Editor (S6): blocks (left prompt, right `rprompt`, "newline before prompt"), segments as a list
  editor (catalog: text, session, path, git, status, executiontime, time, python, node, go, dotnet,
  kubectl, az, aws, docker, os, shell, root/admin, sysinfo), each with enabled, template (text field
  with a token help list), foreground / background (athanor palette names `p:accent`… or a color),
  style (plain / powerline / diamond) and separators; global: transient prompt template (e.g. `❯ `),
  secondary prompt, final space, console title template.
- Preview: `oh-my-posh print primary|right|transient --config <draft> --shell pwsh --pwd <tab cwd>
  --status <n> --execution-time <ms>` on a worker thread, debounced 150 ms, 2 s timeout; output fed
  into the Sample's prompt lines (and shown as a strip on the Prompt page). The draft is written to a
  temp file next to `etherm.omp.json`, never over it, until accepted.
- Starship and Git Bash/WSL prompts: out of scope (their shells keep their own config).

### 5.2 PSReadLine (M12)

The page maps 1:1 to `Set-PSReadLineOption` and to a vetted catalog of handlers:

| Group | Settings |
|---|---|
| Colors (19 tokens) | Default, Command, Comment, ContinuationPrompt, Emphasis, Error, InlinePrediction, Keyword, ListPrediction, ListPredictionSelection, ListPredictionTooltip, Member, Number, Operator, Parameter, Selection, String, Type, Variable. Each "inherit" (= what the profile sets today from the athanor palette) or a color/reference |
| Prediction | PredictionSource (None / History / Plugin / HistoryAndPlugin), PredictionViewStyle (InlineView / ListView), MaximumHistoryCount |
| Editing | EditMode (Windows / Emacs / Vi), ViModeIndicator (None / Prompt / Cursor / Script with Etherm's DECSCUSR cursor per mode), BellStyle (None / Visual / Audible), ShowToolTips, CompletionQueryItems, WordDelimiters |
| History | HistoryNoDuplicates, HistorySearchCursorMovesToEnd, HistorySaveStyle, "don't save lines matching" (AddToHistoryHandler with a regex; preset `password|secret|token|apikey`) |
| Recipes (from Microsoft's `SamplePSReadLineProfile.ps1`) | history prefix search on ↑↓, MenuComplete on Tab, smart quotes/braces insertion, Alt+W save line to history without running, F1 help for the command under the cursor, Ctrl+D Ctrl+C capture screen … each a fixed, reviewed script block in `shell/recipes.rs` |

Defaults: every key absent → `etherm.ps1` contains no `Set-PSReadLine*` call → the session is exactly
today's (the profile's own colors and the existing Ctrl+F handler stay in charge).

Preview: the Sample's command line is tokenized by Etherm from a fixed sample
(`Get-ChildItem -Path $HOME\Desktop -Filter *.log | Where-Object { $_.Length -gt 1MB }  # big logs`,
with an inline prediction and a ListView block); no pwsh needed. "This tab" mode: the reapply chord
applies the draft to the tab when it is at an idle prompt.

### 5.3 The profile hook (one block, documented, backed up)

Two touches to `$HOME\Documents\PowerShell\Microsoft.PowerShell_profile.ps1`, both inert outside Etherm:

```powershell
# (in Set-ShellTheme) Etherm can choose the oh-my-posh config (~/.config/etherm/shell/etherm.omp.json)
$config = if ($env:ETHERM_POSH_CONFIG -and [IO.File]::Exists($env:ETHERM_POSH_CONFIG)) { $env:ETHERM_POSH_CONFIG } else { "C:\Users\Martin\.posh\themes\$poshTheme.omp.json" }
# ...and the cache name follows the config file, not $poshTheme:
$cache = "$env:LOCALAPPDATA\etherm\omp-$([IO.Path]::GetFileNameWithoutExtension($config)).txt"

# (at the end, after Complete-ShellTheme) Etherm: PSReadLine settings from Etherm's settings
if ($etherm -and [IO.File]::Exists("$HOME\.config\etherm\shell\etherm.ps1")) { . "$HOME\.config\etherm\shell\etherm.ps1" }
```

- Etherm sets `ETHERM_POSH_CONFIG` in the shell's environment only when `engine = "custom"`.
- `etherm.ps1` (generated) holds the `Set-PSReadLineOption` calls, the chosen recipes, and registers
  the **reapply chord** `Ctrl+Alt+Shift+F11` (same pattern as today's `Ctrl+Alt+Shift+F12` →
  `InvokePrompt`): it dot-sources `etherm.ps1` again, re-inits oh-my-posh if the prompt config changed,
  and redraws the prompt. Etherm sends it only to tabs at an idle prompt (last OSC 133 mark is `B`
  with no `C` after it); busy tabs get it at their next prompt.
- Installing the hook is an explicit button on the Prompt/PSReadLine pages ("Add the Etherm hook to my
  profile"): shows the diff, writes `Microsoft.PowerShell_profile.ps1.bak-etherm-settings` first,
  inserts between marker comments (`# >>> etherm >>>` / `# <<< etherm <<<`) so it is idempotent and
  removable ("Remove hook"). Implementers do **not** edit the user's profile themselves; they edit
  the copy `apps/etherm/bench/profile-etherm.ps1` and test with it.
- Budget: dot-sourcing an empty or small `etherm.ps1` must add ≤ 5 ms to "prompt on screen"
  (`bench/series.ps1`). Uses `[IO.File]::Exists`, no cmdlets on the path (the profile's own rule).
- Escaping in the generator: strings as single-quoted PowerShell literals with `''` doubling, colors
  validated (`^#[0-9a-fA-F]{6}$` after resolving references), regexes as single-quoted literals,
  recipes only from the catalog. Golden tests cover `'`, `$`, backticks, newlines.
- The notebook has an older profile (memory: phase 3 changes missing there): the README section lists
  the hook for manual install there.

## 6. Performance budget

| Where | Budget | How |
|---|---|---|
| `config` startup phase (`ETHERM_STARTUP_TRACE`) | ≤ 0.5 ms release median including today's athanor reads; no `etherm.toml` = one failed `metadata` call | `toml` serde parse of a small file; built-in schemes are consts; user scheme file read only if referenced; no font enumeration, no `toml_edit`, no settings code at startup |
| Normal start, spare, hotkey | first frame within ±1 ms of `etherm-v0.3.0` (10 interleaved rounds, `bench/series2.ps1`); hotkey ±0.2 ms | The spare applies reloads while hidden (its 250 ms tick already runs), so nothing new happens on the show path. `SHELL`/env changes retire the spare and start the next one (400 ms later, as today) |
| User highlight rules | Compiled on the existing `hl` thread. If not ready when the window is, the first frame goes without highlighting and it attaches on `WM_*` when ready (instead of `join()` blocking). Cap: 200 rules, 1 KB per regex, `RegexBuilder::size_limit` | — |
| Frame cost | Drawer open: ≤ +0.2 ms (a few hundred quads); hints mode ≤ +0.3 ms; minimum contrast ≤ +0.05 ms; nothing when the features are off | HUD (Ctrl+Shift+F12) numbers in each package's acceptance |
| UI text atlas | Today 1024² bold only. Settings needs regular weight and per-family font names: second atlas page created when the drawer opens, freed when it closes | — |
| Live reload | Stamp of `etherm.toml`, `schemes/` dir mtime and (only if used) the athanor files on the existing 250 ms tick; `metadata` ~15 µs each | — |
| Writes | Debounced 500 ms, write to `etherm.toml.tmp` then `MoveFileEx(REPLACE_EXISTING)` (atomic; the reload never reads half a file) | — |

## 7. Security and what not to do

- **Nothing from Ethereon's vault.** Etherm never opens the vault, the MCP or Ethereon's data. No
  config key holds a password, key, token or host IP; SSH profiles are plain commands using the
  user's own `~/.ssh/config` aliases.
- **`etherm.toml` is a plain file** the agent (same PC) could edit, like the PowerShell profile. So it
  must not grant anything the profile couldn't: no keys that disable Ethereon protections (there are
  none in Etherm), and see the next points.
- **Output never causes execution.** Triggers, hints, hyperlink rules: highlight, notify, copy, open
  on explicit Ctrl+click/hint key only. No "run command" or "send text" trigger actions.
- **Opening links never executes local files**: `.exe .com .bat .cmd .ps1 .vbs .js .msi .lnk .scr
  .hta` and similar are revealed in Explorer, not opened. URLs only `http(s)`, `ftp`, `file` (as today's
  regex) plus rule templates that must produce `http(s)`.
- **OSC 52** stays write-only; the setting can turn it off, never enable reading.
- **Paste**: sanitizer on by default inside bracketed paste (strip `ESC[201~` and other C0 except tab,
  CR, LF).
- **Generated PowerShell** is escaped as in §5.3; recipes come only from the reviewed catalog.
- Don't touch `~/.config/athanor/*` or `~/.posh/themes/*` (read only). Don't edit the user's profile
  without the explicit button. Don't change Windows Terminal's settings.
- Don't remember manual window sizes; don't add WebView/egui/Lua; don't parse config per frame; don't
  enumerate fonts at startup; don't make the default look differ in a single pixel.

## 8. Work split

Four packages, one worktree each off `etherm-settings` (`.claude/worktrees/etherm-settings-a` …),
building with `CARGO_TARGET_DIR` pointing to the main repo's `target/` (CLAUDE.md). Each package
**owns whole files**; the hot files are split first (A1) so packages rarely touch the same lines.

### 8.1 Phase 0: A1 foundation (serial, before the others)

A1 lands on `etherm-settings` first (~2 days) and is the contract for B, C, D:

1. `src/config/` module replacing `config.rs`: `mod.rs` (`Config`, `load() -> (Config, Style)`,
   `stamp()`), `schema.rs` (`settings!` macro, `Setting`, `Kind`, `Value`, `Apply`, `REGISTRY`),
   `file.rs` (TOML load with line/col errors, surgical writes with `toml_edit`, atomic save),
   `presets.rs` (§3.3, moving today's `neovim()`, `athanor()`, `dark_plus()`), `schemes.rs` +
   `schemes_gen.rs`, and **empty section files** `sections/{window,appearance,terminal,shell}.rs`
   registered in `sections/mod.rs`, so B, C and D add entries without touching shared lines.
2. Mechanical file splits, no behavior change: render.rs's UI pass (`Quad`, `Icon`, `Sprite`, `Ui`,
   lines ~945–1200) → `src/ui.rs`; view.rs's overlays (highlight application, search matches, link
   underline, panels) → `src/overlay.rs`; main.rs's key table (`tab_key`/`on_key` matches) →
   `src/keys.rs` with `enum Action` + default keymap; main.rs's links (`url_regex`, `link_at`) →
   `src/links.rs`.
3. Call-site stubs the other packages fill: `chrome::build(…, &cfg)`, `overlay::hints(…)`,
   `shell::reapply(…)`, `App::apply(old, new)` with the `Apply` bits.
4. `etherm --print-config [--defaults]`, `ETHERM_CONFIG_DIR`, live reload of `etherm.toml`.
5. Tests: defaults → identical `Style` to today's three presets; TOML roundtrip; capture equality
   (G1, G2 below).

### 8.2 Phase 1: four packages in parallel

| Pkg | Scope (features) | Owns (files) | Touches lightly (coordinate) |
|---|---|---|---|
| **A2 Core UI** | M2 drawer, widgets, search, undo, auto-save; M13 palette; M9 keys page + recorder; M10 profiles (+ ≡ menu from profiles); M11/S7 hotkey, spare, autostart, toggle mode; M3 import UI; C9, C10 | `src/settings/{mod,widgets,draw,textfield,list,color,fontpick,keyrec,sample}.rs`, `settings/sample.vt`, `src/palette.rs`, `src/keys.rs`, `src/config/*` except other packages' section files, `src/config/sections/window.rs`, `src/ui.rs`, `shaders/ui.hlsl`, `src/hotkey.rs`, `src/spare.rs`, `src/pty.rs` (profile command lines/env), `scripts/gen-schemes.py`, `main.rs` | — (A2 is main.rs's owner; others send one-line hook requests) |
| **B Appearance** | M4 fonts (+ picker backend: enumeration, `IsMonospacedFont`), M5 cursor, M6 visual window keys, M7 tabs/title bar extras, S4, S5 backdrop/opacity, S10 font features, S8 badges, C1, C2, C4–C7 | `src/render.rs` (minus `ui.rs`), `shaders/cells.hlsl`, `src/glyphs.rs`, `src/chrome.rs`, `src/os.rs`, `src/view.rs` (resolver, cursor, contrast), `src/config/sections/appearance.rs` | `ui.rs` (new icons for tab badges/shell icons: B adds `Icon` variants + paths; A2 reviews) |
| **C Output** | M8 highlighting, S1 hints, S2 link rules, S3 selection/paste, S9 bell, S8 timings (durations per mark, long-command notify), C3 triggers, C8 search | `src/highlight.rs`, `src/overlay.rs`, `src/links.rs`, new `src/hints.rs`, `src/select.rs`, `src/paste.rs`, `src/marks.rs`, `src/emu.rs` (bell, OSC 52 option, triggers), `src/config/sections/terminal.rs` | `keys.rs` (adds `Action::Hints`, search toggles: append-only), `session.rs` |
| **D Shell** | M12 PSReadLine, S6 prompt editor, hook install/remove, reapply chord, Sample's prompt/PSReadLine lines | new `src/shell/{mod,psreadline,prompt,recipes,hook}.rs`, `apps/etherm/shell/` (templates), `apps/etherm/bench/profile-etherm.ps1`, `src/config/sections/shell.rs`, README section "Shell settings" | `settings/sample.rs` (D provides `shell::sample_lines(&Config) -> Vec<u8>`; A2 calls it) |

### 8.3 Interfaces between packages

```rust
// A1 → everyone
pub struct Config { pub appearance: Appearance, pub font: Font, pub cursor: Cursor, pub window: Window,
    pub tabs: Tabs, pub terminal: Terminal, pub selection: Selection, pub paste: Paste,
    pub highlight: Highlight, pub links: Links, pub hints: Hints, pub search: SearchOpts,
    pub keys: Keymap, pub hotkey: HotkeyCfg, pub startup: Startup, pub profiles: Profiles,
    pub prompt: Prompt, pub psreadline: PsReadLine }      // fields generated by each section's settings!
pub fn config::load() -> (Config, Style);                  // Style stays the renderer's input
pub fn config::effective(cfg: &Config, profile: &str) -> Config;   // profile overrides applied
pub fn config::resolve_color(c: &ColorRef, pal: &Palette) -> u32;
pub enum Action { NewTab, CloseTab, …, Send(String), Settings, Palette, Hints, … }

// A2 widgets → C and D (custom pages)
pub trait Page { fn rows(&self, cfg: &Config) -> Vec<Row>; fn on_change(&mut self, key: &str, v: Value, draft: &mut Config); }
pub fn widgets::list_editor(items: &[Value], item_schema: &[Setting], …);

// B → A2
pub fn render::monospace_families() -> Vec<String>;        // lazy, cached
pub fn render::font_features(family: &str) -> Vec<(Tag, String)>;
// C → A2
pub fn highlight::test_spans(rules: &HighlightCfg, line: &str) -> Vec<Span>;   // the rule tester
// D → A2
pub fn shell::write(cfg: &Config) -> io::Result<()>;      // etherm.ps1 (+ etherm.omp.json)
pub fn shell::reapply(tab: &Session);                       // chord if idle, else queued
pub fn shell::preview_prompt(draft: &serde_json::Value, cwd: &Path) -> Receiver<Vec<u8>>;
pub fn shell::sample_lines(cfg: &Config) -> Vec<u8>;
```

### 8.4 Order and dependencies

```
A1 foundation ──┬── A2 core UI ───────────────┐
                ├── B appearance ─────────────┤
                ├── C output ─────────────────┼── integration on etherm-settings (A2) ── user test ── main
                └── D shell: writer, hook,    │
                     PSReadLine page (generic │
                     rows) ── prompt editor ──┘   (needs A2's list editor; starts once A2 lands widgets)
```

- B, C and D work against the registry: their settings appear in the drawer automatically once A2's
  generic rows exist; until then they test through `etherm.toml` + live reload.
- Merge order into `etherm-settings`: A1, then whichever is green; A2 resolves `main.rs` hooks.
- Into `main` only after the user tries it. Version then `etherm-v0.4.0` (minor: new features, no
  breaking change; Etherm's version lives only in `apps/etherm/Cargo.toml` and `Cargo.lock`).

### 8.5 Acceptance

Global (every package, before merging into `etherm-settings`):

| # | Check |
|---|---|
| G1 | No `etherm.toml` (`ETHERM_CONFIG_DIR` → empty temp dir): captures at `ETHERM_DPI=120` of splash + prompt, the highlight sample, two tabs with hover, are byte-identical to `etherm-v0.3.0` (`PrintWindow(PW_RENDERFULLCONTENT)` from Windows PowerShell 5.1) |
| G2 | `etherm --print-config --defaults > etherm.toml`: same captures, identical |
| G3 | Startup: `config` phase ≤ 0.5 ms; normal start and hotkey series within noise of `etherm-v0.3.0` (§6) |
| G4 | `cargo test -p etherm` and `cargo build -p etherm` with no warnings |
| G5 | Editing `etherm.toml` in an editor changes an open test window in ≤ 300 ms; a syntax error shows the message line and keeps the previous look; no crash |
| G6 | Test hygiene: `ETHERM_TEST=1` windows only (no focus, bottom of z-order); never kill or replace the installed Etherm / its resident spare or Ethereon; `ETHERM_NO_SPARE=1` and `ETHERM_HOTKEY=F24` for spare tests; remove `NO_COLOR` inherited from Claude Code before judging colors; `cargo clean` when done (CLAUDE.md disk rule) |

Per package:

| Pkg | Checks |
|---|---|
| A | Registry test: every entry has label, help, default, a valid TOML path, and `get(set(x)) == x`; `toml_edit` writes keep comments and unknown keys; reset deletes the key. Captures: drawer open on each section at 96 and 120 DPI; search "curs" lists only cursor rows; keyboard walk with posted `WM_KEYDOWN`; palette scheme preview then Esc → capture identical to before; auto-save writes after 500 ms and `etherm.toml` diff is one line; importer fixtures (WT, iTerm2, base16, Ghostty, Alacritty) |
| B | Unit tests of cell metrics (JetBrains Mono 10.5 pt at 120 DPI = 10×23 with line_height 1.0; values for 1.2 and cell_width 0.9); captures per cursor shape, antialias mode, tab extras; HUD frame time ≤ 0.35 ms with everything on; opacity/backdrop verified with `DwmGetWindowAttribute` (PrintWindow can't show Acrylic) and a manual screenshot for the user |
| C | Tests: user rules (group, case, shells filter), rule tester spans, hint labels (deterministic, nearest-first, no label is a prefix of another), link templates, delimiter/smart selection, paste sanitizer drops `ESC[201~`, executables are never opened. Captures: hints mode on the Sample |
| D | Golden files: `etherm.ps1` from fixture TOMLs; default config → no `Set-PSReadLine*` lines; escaping cases; omp JSON roundtrip keeps unknown fields; preview runner timeout. With `bench/profile-etherm.ps1` + hook: prompt-on-screen delta ≤ 5 ms (`bench/series.ps1`); reapply chord at an idle prompt changes the PSReadLine colors in a capture; a busy tab gets it after its command ends |

### 8.6 A1 handoff

A1 is on `etherm-settings` (commits `Etherm settings A1: ...`). Behavior is the same as `etherm-v0.3.0`
(G1/G2 captures identical; the only exception is the splash picture, which is random per launch). The
`config` startup phase is ~0.05 ms: `load_all` runs on a thread from the top of `run()` and the window
joins it right before the shell (`trace::mark("config-start")` / `"config"`).

**What exists**

| Where | API |
|---|---|
| `config/mod.rs` | `Config` (one field per table: `appearance font cursor window tabs titlebar terminal selection paste highlight highlight_groups highlight_tones links hints search keys hotkey startup profiles prompt psreadline`), `Palette`, `Style` (+ `font_differs`), `config_dir()` (`ETHERM_CONFIG_DIR` or `~/.config/etherm`), `load_all(prev) -> Loaded { cfg, style, issues, watch }` (a file with errors gives `prev` or defaults, plus the issues), `Loaded::message()`, `Watch::stamp()`, `load() -> (Config, Style)`, `diff(a, b) -> (Apply, Vec<&str>)`, `effective(cfg, profile)` (stub: returns `cfg`) |
| `config/schema.rs` | `Value`, `Field` (bool, ints, f32/f64, String, `Vec<String>`, `Value`, `ColorRef`, `choice!` enums, `Auto<T>`), `Auto<T> { Preset, Set(T) }` (`"auto"` in TOML; `.or(preset)`, `.get()`), `choice!`, `Kind`, `Apply` (`PALETTE FONT GRID CHROME HIGHLIGHT KEYS WINDOW SHELL NEW_TABS HOTKEY RESTART`), `Section` (15 drawer sections), `Setting { key, section, label, help, kind, default, get, set, apply, since }`, `settings!` |
| `config/sections/mod.rs` | `all()`: every `Setting`, in `--print-config` order |
| `config/file.rs` | `FILE`, `lookup(key)`, `parse(text) -> (Config, Vec<Issue>)` (unknown key = warning, bad value or syntax = error, with line:col), `print_config(cfg, defaults)`, `Doc::{open, from_text, text, get, set, remove, save}` (`toml_edit`: keeps comments and unknown keys; setting a default removes the key; `save` writes `.tmp` + rename) |
| `config/presets.rs` | `Env::from_env()`, `resolve(cfg, env) -> Resolved { style, athanor, scheme_file, problems }`; `auto` = v0.3.0's `load()` exactly |
| `config/schemes.rs` | `builtins()` (51 from `termschemes.json` + Ethereon Neovim + Dark+ + `athanor:*`), `find(id, athanor_dir, config_dir)`, `parse_user` (`schemes/<id>.toml`), `ColorRef` (`fg bg cursor selection dim accent ansi:N #rrggbb #rrggbbaa`), `resolve_color` |
| `keys.rs` | `Action` (+ `id`, `parse`, `anywhere`), `ACTIONS` (TOML ids), `Chord`, `Keymap::new(&cfg)` (defaults only today) / `find(vk, mods, anywhere)`, `App::run_action(&Action) -> bool` |
| `overlay.rs` | `Frame`, `highlight`, `search`, `link`, `hints` (stub), `panels` (search bar, HUD, the config notice line, exit message) |
| `hints.rs` | `Hints` (empty), `ViewState::hints` (always `None`) |
| `shell/mod.rs` | `write(&Config) -> io::Result<()>`, `reapply(&Session)` (both no-ops) |
| `highlight.rs` | `for_shell(shell_name, &Config) -> Highlighter`, `profile(shell_name)` |
| `chrome.rs` | `Chrome::build(…, maximized, cfg: &Config, out)` (`cfg` unused yet) |
| `main.rs` | `App { cfg, watch, stamp, notice, keymap, … }`, `reload_config` (250 ms timer), `App::apply(&old_cfg, style)`, `set_notice`; `--print-config [--defaults] [file]` (PowerShell does not redirect a GUI app's stdout: pass a file) |

**Adding a setting.** One line in the section file you own; nothing shared changes:

```rust
// sections/appearance.rs, inside `pub struct Cursor in cursor, section Cursor { … }`
shape: CursorShape = CursorShape::Block, Kind::Choice(CursorShape::CHOICES), apply CHROME,
    "Shape", "Block, bar or underline.";
```

Read it where it's used (`self.cfg.cursor.shape`, or `cfg` passed down). The registry test covers
label/help/TOML path/roundtrip for every entry automatically; `--print-config` and the drawer pick it up.
A new table: a `pub struct X in x [as "a.b"], section S { }` block in your file plus one field line in
`Config` (`config/mod.rs`). Lists and maps (`[[highlight.rule]]`, `[keys]`, `[profile.<name>]`) are one
setting holding a `Value` (`Kind::List` / `Kind::Map`): a key that matches a setting takes the whole
subtree. Root-level keys use `as ""` (key = field name; fixed in A2, see §8.7). Settings carried by `Style` (palette, fonts,
size, cell metrics) go through `presets::resolve`; everything else is read from `Config` directly.

**Apply.** On reload `App::apply` computes `diff(old, new)` and does each step once: a `Style` change
→ palettes, caption, menus and `set_font()` if `font_differs`; `KEYS` → `Keymap::new`; `HIGHLIGHT` →
rebuild highlighters of tabs that have one on; `SHELL` → `shell::write` + `shell::reapply` per tab;
`GRID` → `fit_grid`; `GRID | CHROME | HIGHLIGHT` → render. `WINDOW`, `HOTKEY`, `NEW_TABS`, `RESTART`:
no-op hooks (A2/B fill them).

**Ownership after A1** (§8.2 plus the new files): A2 `main.rs`, `keys.rs`, `ui.rs`, `config/{mod,schema,file,presets,schemes,schemes_gen}.rs`,
`config/sections/{mod,window}.rs`, `scripts/gen-schemes.py`; B `render.rs`, `view.rs`, `chrome.rs`,
`os.rs`, `sections/appearance.rs` (adds `Style` fields and lines in `presets::resolve`: append-only,
A2 reviews); C `overlay.rs`, `links.rs`, `hints.rs`, `search.rs`, `select.rs`, `paste.rs`, `bell.rs`,
`highlight.rs`, `marks.rs`, `emu.rs`, `sections/terminal.rs` (new `Action`s appended to `keys.rs`);
D `shell/*`, `sections/shell.rs`.

**Hooks per package**

- **B**: `chrome.build(…, &self.cfg, …)` is already called every frame; `view::build` gets the
  palette and `ViewState`; cursor style/blink live in `view.rs`/`main.rs` (`TIMER_BLINK`: ask A2 for
  the one-line hook). Window cols/rows are already `Auto` settings in `[window]` (`apply RESTART`).
- **C**: `overlay::hints` is called after `link` and before the cursor; `highlight::for_shell` is the
  only place highlighters are built (startup thread, new tab, toggle, reload). Bell: `App::on_bell`.
  Selection: `select_press/drag/release`, `right_click`, `copy`. Paste: `App::paste`. Search:
  `search_open/close/key/char/paste`. Wheel lines and key → search wiring are in `main.rs`: ask A2.
- **D**: fill `shell::write` / `shell::reapply`; they already run on any `apply SHELL` change.
- **A2**: profiles via `config::effective`; `Keymap::new` reads `[keys]`; the drawer reads
  `sections::all()` and writes through `file::Doc` (the watcher then reloads like any edit).

**Testing.** `ETHERM_CONFIG_DIR=<temp dir>` for every test window (never the user's folder).
`etherm --print-config --defaults <dir>\etherm.toml` gives the all-defaults file for G2.

### 8.7 A2 handoff

A2 is on `etherm-set-a2` (commits `Etherm settings A2: ...`). G1 holds: with no `etherm.toml` the
captures (debug and release, 120 DPI) are identical to A1's, and stay identical after opening the
palette, previewing a font and pressing Esc. Startup is within noise (config ~3 ms on a debug build
like A1, first present unchanged). The drawer, the palette and their atlas growth cost nothing until
opened.

**What exists**

| Where | What |
|---|---|
| `settings/mod.rs` | `Edits` (committed / saved / start, undo and redo coalesced per row within 1.5 s, 500 ms debounced save through `file::Doc`, per key: tables are diffed key by key), `Drawer` and its keyboard / mouse handling, list and color popups, key recorder, importers, C10 compare |
| `settings/rows.rs` | Rows from the registry (`sections::all()`): generic editors for every `Kind`, special pages for `[keys]` and `[profile.*]`, `Target::Path` for values inside a `Value` (lists, maps, profile fields), search (`word_hit`: substring or initials) |
| `settings/draw.rs` | The drawer (540 px: header, search, rail, rows, footer), popups |
| `settings/sample.rs` | Sample terminal output (`bytes(cols)`); `prompt_lines` is where D's `shell::sample_lines` goes |
| `settings/fontpick.rs` | Monospace families on a thread: the embedded ones, then B's `render::monospace_families()` (merged) |
| `palette.rs` | Ctrl+Shift+P: actions, profiles, schemes / fonts (previewed, Esc reverts), choices, toggles, setting jumps |
| `keys.rs` | `[keys]` read and validated (`Keymap::new` → `problems`), `send = "..."` bindings, `Action::{Settings, Palette, NewTabProfile, Unbound}` |
| `pty.rs` | `profiles(cfg)`, `for_profile(cfg, id)`: built-ins plus `[profile.<id>]` (`name command cwd env hidden` and any section as override) |
| `config/import.rs` | Scheme importers (WT, iTerm2, base16, Ghostty, Alacritty), WT profiles (C9) |
| `config/sections/window.rs` | `[keys]`, `[hotkey] combo mode toggle_height autostart`, `[startup] splash start_dir gpu`, `[profiles] default`, `[profile.*]` |
| `main.rs` | `WM_TEST` (test mode only), dropdown (S7), `style_for(profile)`, `apply_hotkey`, `ui_overlays` |

**Settings from other packages** need nothing: every registry entry gets a row in its section, with
the control its `Kind` asks for (`Kind::Items` / `List` / `Map` get list editors with add and remove).
Root keys with `as ""` work now (the macro takes the table as `tt`; before it produced `.key`).
`--print-config` writes an empty `Kind::Items` list as a comment, so a `[[table.key]]` added by hand
later still parses.

**Hooks left for others** (one line each, in `main.rs`): `wheel_lines()` (C), `blink_ms()` (B; both
`SetTimer(TIMER_BLINK)` calls use it; on `etherm-settings` both now call `view::blink_ms()` and the
method is gone), `sample::prompt_lines` (D). Key → search goes through
`Action::Find` and `search_key` as before.

**Known gaps**: the dropdown appears without a slide; the palette fades in (no scale); no file
dialog in test mode; `Kind::Path` has no folder picker. (Highlighting per profile and the profile
hook button: done, §8.12.)

### 8.8 Package B status (appearance)

On branch `etherm-set-b` (commits `Etherm settings B: ...`). No file and the all-defaults file give
captures identical to `etherm-v0.3.0` (sample and two-tab hover); startup unchanged (main → window
shown 43-45 ms vs 47 ms for v0.3.0, 12 runs each).

**Done.** `[font]` weight, bold_weight, italic, line_height, cell_width, features (FONT|GRID through
`Style::font_x`); `[cursor]` shape, blink, blink_ms, color, text_color, unfocused; `[appearance]`
scheme_light, minimum_contrast, bold_is_bright, faint_mix; `[window]` margin, padding_*, border,
radius, scrollbar, opacity, backdrop, unfocused_dim; `[tabs]` icon, title, close_button, max_width,
new_tab_label, menu_button, badge_activity, badge_exit. Unit tests: cell metrics (10x23; 1.2 → 10x28;
cell_width 0.9 → 9; 1.2 → 12), GSUB feature list, WCAG contrast, feature tags. For the drawer:
`render::monospace_families()` and `render::font_features(family)` (A2: a `Kind::Font` picker and a
`Kind::Features` checklist can call them; both are cached / cheap and never run at startup).

**Not done.** C1 custom pixel shader, C2 background image, C4 title-bar items, C7 cursor trail, the
tab folder delay (`session.rs`, not B's), bell / running badges (need hooks in `main.rs`).
`[titlebar]` stays empty.

**Hooks B added outside its files** (all marked `Paquete B:`):

- `main.rs` (A2): `view::set_look(&cfg)` in `run()` before the window is measured and at the top of
  `App::apply`; `os::backdrop(hwnd, true)` after `os::caption`; in `apply`, `WINDOW` →
  `renderer.set_translucent` + `os::backdrop`, `CHROME` → `restart_blink`; `BLINK_MS` replaced by
  `view::blink_ms()`; `chrome::Tab::of(t, &cfg)` in `render`; `view::scrollbar(auto)` for the bar
  (marks on the bar kept the automatic rule; on `etherm-settings`, after C, they follow the bar: see §8.11); `WM_SETTINGCHANGE` reloads when `scheme_light` is set.
- `emu.rs` (C): field `term_opts` and `Emu::set_cursor_default(style)` (changes `Term`'s default
  cursor without touching other options).
- `config/mod.rs` / `presets.rs` (A2, append-only): `Style::font_x` and its `font_differs` line; the
  `scheme_light` block before the font lines in `resolve`.
- `ui.rs` (A2): `Icon::Glyph(char)` (a Symbols Nerd Font Mono glyph) for the shell logos.
- `Cargo.toml`: `Win32_Graphics_DirectComposition`.

### 8.9 Package C status (branch `etherm-set-c`)

Done: M8 highlighting, S1 hints, S2 link rules, S3 selection/paste, S9 bell, S8 timings, C3
triggers, C8 search options. All settings are in `sections/terminal.rs` (tables `terminal selection
paste highlight highlight.groups highlight.tones links hints search bell commands triggers`); the
README section "Output" documents them. Defaults reproduce v0.3.0 (G1/G2 captures identical outside the
random splash picture); every extra starts off.

- Lists: `[[highlight.rule]]` (regex, fg, bg, bold, italic, underline, group, case, shells, enabled),
  `[[links.rule]]` (regex, url http(s) only, case), `[[hints.pattern]]` (regex, group),
  `[[triggers.rule]]` (regex, action = taskbar/sound/flash/bell, case). Validated when read: unknown
  fields, bad regex and bad colors are errors with line:col; regexes are size-limited.
- `[[triggers.rule]]` instead of a root `[[trigger]]`: the `settings!` macro's `as ""` arm never
  matches (the table arrives as an opaque `literal` fragment), so root keys get a leading dot. A2: fix
  `@key` (match `$tbl:tt`) before anyone needs a root key.
- Keys: `Action::Hints` (`"hints"`, Ctrl Shift Space) appended to `keys.rs`; that chord no longer
  reaches the shell (it sent NUL). Search: Alt R / Alt C inside the bar.
- Hooks in `main.rs` (each marked `Paquete C`): `emu::set_options` before the first tab in `run()`;
  `self.output_apply()` at the top of `App::apply`; `self.modal_key(vk, m)` in `on_key` before the
  search; `wheel_lines` in `on_wheel`; `self.output_events(i)` replaces the bell handling in
  `after_output` / `on_wake`. `view.rs`: `overlay::highlight(…, r)` and `overlay::hints(&mut f, emu, v,
  pal, r)` get the renderer (bold/italic glyphs, labels, timings).
- `emu.rs`: `Emu::marks()` is now incremental (full scan only after OSC 133 or when a mark was erased;
  otherwise the cached list is shifted): 4.3 ms → 3 µs per call with 10 000 lines and 193 marks.
- Performance: `cmd /c type` of a 30 MB log (IPs, URLs, paths, errors) with default highlighting, 5
  alternating release runs: base 24.4 s wall / 15.2 s CPU, package C 22.7 s / 13.9 s (ConPTY-bound and
  noisy: no slowdown). `bench_spans`: 1.1 µs per line (default rules), 1.0 µs (network profile).
- Test-only: in debug builds with `ETHERM_TEST=1`, F24 opens hints and F23 a sample paste prompt
  (Ctrl can't be posted).

### 8.10 Package D status (branch `etherm-set-d`)

Done: everything in D's row except the drawer widgets, which are A2's.

- Settings (`sections/shell.rs`): `[prompt]` (engine, transient, newline, right, symbol, path_style,
  time_format, git_fetch_status, console_title), `[prompt.show]` (20 segments), `[prompt.colors]` (9),
  `[psreadline]` (prediction_source, prediction_view, prediction_key, edit_mode, vi_indicator, bell,
  show_tooltips, completion_query_items, word_delimiters, history_*), `[psreadline.colors]` (19 tokens),
  `[psreadline.recipes]` (8). Every one is `auto` = what the profile does; `Config` gained
  `prompt_show`, `prompt_colors`, `psreadline_colors`, `psreadline_recipes`.
- Writer (`shell::write`, `shell::sync` at startup), golden files in `apps/etherm/shell/golden/`
  (`ETHERM_BLESS=1 cargo test -p etherm shell` rewrites them), generated scripts parsed by pwsh in a test.
- Reapply: `Emu::at_prompt` (OSC 133 B/A/C/D, cleared by Enter in `App::write`) + `shell::poll` from
  `on_wake` for tabs that were busy.
- Profile block: `shell::hook::run(connect, yes, owner_hwnd)` (dialog with the diff, backup, write);
  `Profile::read(path)?.status()` gives Connected / Outdated / Disconnected for the button's label.
- Prompt editor model: `shell::prompt::PromptDoc` (`open`, `segments`, `set`, `remove`, `move_to`,
  `add`, `save`) over `~/.config/etherm/shell/prompt.omp.json`; `prompt::preview(json, paths, cwd, width)`
  renders on a thread (2 s limit) for a debounced preview.
- Sample: `shell::sample(cfg, pal, cwd, cols)` (VT bytes; `sample::lines` with a prompt already rendered) and
  `etherm --shell-sample <file>`.

The three drawer pieces that were pending here (profile button, segment list, Sample prompt pane)
are done on `etherm-settings`: §8.12.

### 8.11 Integration on `etherm-settings` (A2 + B + C + D)

Merged in that order (`git merge --no-ff`; D last), each with `cargo test -p etherm` and a debug build
without warnings. What the merges changed beyond putting both sides together:

- `main.rs`: A2's `on_key_with` carries C's `modal_key` (after the exited check, before search);
  `apply` runs `output_apply` (C), then `view::set_look` (B), then A2's `sync_style` (profiles);
  WINDOW / CHROME (B) sit next to HOTKEY (A2). A2's `blink_ms()` and `wheel_lines()` stubs are gone:
  both `SetTimer(TIMER_BLINK)` calls use `view::blink_ms()` and `on_wheel` reads
  `terminal.wheel_lines`. A2's render loop (retry when the UI atlas fills) builds the tabs with
  `chrome::Tab::of` and the bar with `view::scrollbar`.
- `keys.rs`: `Settings Palette NewTabProfile Unbound` (A2) and `Hints` (C): 26 named actions, 26
  labels (Hints after Find); a test checks that no two default chords overlap.
- `emu.rs`: B's `term_opts` + `set_cursor_default` and C's `Options` live together; C's
  `configure` (scrollback, word delimiters) now writes through `term_opts`, so a reload doesn't
  reset B's default cursor shape.
- B's workarounds for the old full-history marks scan are gone now that `Emu::marks()` is
  incremental: the failed-command dot reads the last finished mark up to the cursor (no 300-line
  look-back, no 200 ms throttle; still `try_lock`), and the bar's marks show whenever the bar does
  (`scrollbar = "always"` included).
- `settings/fontpick.rs`: the embedded families, then `render::monospace_families()` (which now
  also skips symbol fonts, as A2's list did). `font.features` got its checklist later (§8.12).
- Triggers stay at `[[triggers.rule]]` (C's choice while root keys were broken); A2's macro fix
  would allow a root `[[trigger]]`, but moving it changes the file format C documented.
- D: `apply` adds `SHELL` when the style changes and D's options depend on it, before A2's
  `sync_style` overwrites `base`; `Emu::at_prompt` sits with B's and C's fields and `prompt_state`
  runs after C's `osc(…, cmd, …)` in both OSC endings of `feed_inner` (C split `feed`). D's drawer
  pieces: §8.12.

### 8.12 Finishing on `etherm-settings`

Done after the merges (one commit each):

- **Shell pages of the drawer.** Prompt and PSReadLine start with a button row: "Connect to my
  profile" / "Disconnect from my profile" / "Update the Etherm block in my profile", labelled from
  `Profile::read(path)?.status()`, with the state on the right; it runs `shell::hook::run(connect,
  test_mode, Some(hwnd))` (diff dialog and timestamped backup; test mode skips the dialog). With
  `engine = "custom"` the Prompt page lists the segments of `shell/prompt.omp.json` per side
  (`RowKind::Seg` / `SegField`): open one for Shown (`[prompt.show]`), template, text color,
  background (palette names step with Left / Right, or type `p:name` / `#rrggbb`), style
  (plain / powerline / diamond) and Up / Down / to the other side; Alt+Up / Alt+Down move the
  selected one, Delete removes it, "Add a segment" opens the catalog (one that `[prompt.show]` hides
  is switched on). Segment edits write the file at once and are not part of Ctrl+Z or "Revert all".
- **Sample on the shell pages**: `shell::sample::lines` with the primary prompt that oh-my-posh renders
  from the current config (`prompt::preview` on a thread, 150 ms after the last change, as wide as the
  columns visible beside the drawer); the other pages show `sample::bytes` with that prompt.
- **The "≡ as ««" capture** was not the atlas: cmd's `type` reads 512 bytes at a time and the
  three-byte `≡` fell across a boundary, so ConPTY sent two U+FFFD. The replacement character comes
  from Windows' fallback almost two cells wide and the cell clip left its left half (which looks like
  «). A single-cell glyph from the fallback that overflows by more than half a cell (outside ASCII and
  the private use area) is now scaled down to fit (`render::fit_scale`, test
  `replacement_char_fits_its_cell`); small overflows (≡ at 1.27 cells) draw as before.
- **Per profile**: `[profile.<id>.appearance]` and `[profile.<id>.cursor]` apply to that profile's tabs
  (`App::publish_look` on tab switch, reload and at startup with `etherm <id>`), and each tab builds its
  highlighter from its profile's config (`App::tab_cfg`; Ctrl+Shift+H too). `[window]` (margin,
  padding, border, radius, opacity, backdrop, scrollbar, unfocused dim) stays per window: one frame
  for all tabs, and a padding per tab would resize the grid on every switch.
- **`theme`**: `etherm.ps1` wraps the profile's `Complete-ShellTheme` once per session. Before the
  original runs, the colors Etherm had covered go back (so the new theme's become the profile's, the
  ones "auto" returns to); after it, `etherm.ps1` loads again (colors, options, keys and Etherm's
  prompt). Works with `Set-ShellTheme -Defer` too; when `etherm.ps1` itself calls `Set-ShellTheme`
  (removing Etherm's prompt) it does not reload. Without that function in the profile, nothing.
- **Font features**: the row opens a checklist of the main font's single-glyph features
  (`render::font_features`); Enter or a click toggles one and saves, "Edit as text" opens the text
  (for `-calt` or a tag the font doesn't list). The file keeps the list of tags.
- Test mode creates the window with `WS_EX_NOACTIVATE`, so closing the focused window never
  activates a test window.

## 9. Sources

Windows Terminal 1.24/1.25 release posts (devblogs.microsoft.com/commandline), Ghostty config reference
(`ghostty +show-config --default --docs`, ghostty.org/docs), `Set-PSReadLineOption` docs
(learn.microsoft.com/powershell/module/psreadline/set-psreadlineoption), PSReadLine's
`SamplePSReadLineProfile.ps1`, WezTerm `hyperlink_rules` / Quick Select docs, Kitty hints kitten docs,
Alacritty `[hints]`, iTerm2 triggers / smart selection / badges docs, oh-my-posh `print` and
`transient_prompt` docs.

## User decisions (2026-12-11)

1. Profile hook: an explicit button in Etherm's settings ("Connect to my profile") that shows the diff, saves a backup and adds the marked block. On the desktop the coordinator leaves it installed once package D is done; on the work notebook the user presses it.
2. Saving: automatic (debounced), with Ctrl+Z and "Revert all"; list previews (schemes, fonts, palette) are kept only on Enter.
3. Settings open as the drawer over the live tab (Ctrl+, and the menu).
