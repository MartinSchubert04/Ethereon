# Etherm inside Ethereon: plan

Temporary brief for branch `etherm-embed`. Delete when merged; what survives goes to `docs/PLAN.md`,
`apps/etherm/README.md` and header comments.

## The request

Etherm must open **inside Ethereon, as a tab**, exactly like a pwsh or Git Bash tab today (same tab
strip, tiles, workspaces, Ctrl+T, close, rename, restore after update). The point of Etherm was to have
a native terminal *inside* Ethereon. A separate Etherm window stays available (tray, standalone
installer) but is not the main path anymore.

## User-facing result

- New tab (Ctrl+T): first row "Etherm" opens a tab with the default shell drawn by Etherm.
- Settings → Etherm: "Local terminals open in: Ethereon / Etherm". With Etherm, every local shell tab
  (pwsh, PowerShell, cmd, Git Bash, WSL) is an Etherm pane. Default: Etherm when installed.
- An Etherm pane behaves like a TermPane: tab title from the folder (cwd), close on exit, tiles,
  workspaces, focus with the mouse or Ethereon's keys, session restored after an update.
- Ethereon's menus, Quick open, dialogs, toasts and drawers appear **over** the terminal (no airspace
  holes visible to the user).
- Etherm keeps its own look (`etherm.toml`), its settings drawer (Ctrl+,) and palette work inside the pane.

## Architecture

One Etherm **host process per Ethereon process**: `etherm.exe --embed <parent-hwnd>` started by
Ethereon's Rust side with piped stdin/stdout. It hosts any number of **panes**; each pane is a
`WS_CHILD | WS_CLIPSIBLINGS` window of Ethereon's top-level HWND (cross-process child windows are
legal Win32) with one session, no title bar, no tab strip, no window frame, no splash/resize of the
parent. Rendering, ConPTY, config, highlighting, search, hints, settings drawer: the same code as a
normal Etherm tab. Shared glyph atlas and device across panes (fast open: target < 30 ms from `open`
to first frame with the host already running; the host is started lazily on the first pane, or at
Ethereon start when Etherm is the default for local terminals, so the first pane is also fast).

Rects are in **physical pixels, client coordinates of the parent HWND** (the webview fills the client
area, so `getBoundingClientRect() * devicePixelRatio` maps 1:1; Ethereon's Rust side does no math).

### Protocol (JSON Lines, one object per line, UTF-8)

Ethereon → Etherm (stdin):

| op | fields | meaning |
|---|---|---|
| `open` | `id` (u64), `shell` (Ethereon local shell id or null = default), `cwd` (string or null), `rect` [x,y,w,h], `visible` bool, `focus` bool | create a pane |
| `bounds` | `id`, `rect` | move / resize (coalesce: only the last per id per tick matters) |
| `visible` | `id`, `visible` | show / hide (tab switched away, workspace member hidden) |
| `holes` | `id`, `rects` [[x,y,w,h]...] (parent client coords) | Ethereon overlays covering the pane: exclude them with `SetWindowRgn` so the webview shows through. Empty list = whole pane |
| `focus` | `id` | give keyboard focus to the pane |
| `blur` | — | Ethereon took focus back (webview); stop drawing the focused cursor |
| `input` | `id`, `text` | type text into the pane's shell (snippets, paste from Ethereon) |
| `keys` | `chords` ["ctrl+t","ctrl+tab",...] | chords Etherm must NOT handle in panes, but forward as `key` events. Sent once after start and whenever Ethereon's shortcut prefs change |
| `close` | `id` | kill the pane's session and destroy its window |
| `quit` | — | close everything and exit (also: stdin EOF = quit) |

Etherm → Ethereon (stdout; nothing else may be printed on stdout):

| ev | fields | meaning |
|---|---|---|
| `hello` | `version` | host started |
| `ready` | `id`, `hwnd` | pane created and drawn once |
| `title` | `id`, `title` | shell title (OSC 0/2) |
| `cwd` | `id`, `path` | OSC 7 / OSC 9;9 working directory |
| `focus` | `id` | the pane got focus (click): Ethereon marks it active |
| `key` | `id`, `chord` | a forwarded chord (see `keys`) |
| `bell` | `id` | bell |
| `exit` | `id`, `code` | the shell exited (Ethereon closes the tab like a local tab) |
| `error` | `id` (optional), `message` | something failed |

Shell ids map like `apps/desktop/src-tauri/src/etherm.rs::shell_args` (powershell, cmd, wsl, gitbash,
pwsh/null = default). If the host process dies, Ethereon shows each pane's "process ended" state with a
Reopen button (like a dropped connection) and restarts the host on demand.

### Focus and keys

Clicking the child focuses it (Windows attaches the input queues of parent and child automatically).
Etherm reports `focus`. Ethereon gives focus with `focus`; when the webview is clicked it takes focus
by itself and Ethereon sends `blur`. Chords listed in `keys` are forwarded, everything else is the
terminal's (Ctrl+C/V/F, Ctrl+, etc. stay Etherm's). Alt+F4 / window keys must reach the top-level window.

### Airspace

Ethereon computes, for each visible pane, the rects of its overlays that intersect the pane (menus,
Quick open, dialogs, Drawer, toasts, tooltips, Select lists, approval popups, the titlebar context
menu...) and sends `holes` whenever they change (open, close, move). Use a single registry in the
frontend (e.g. an `overlay` action `use:overlay` on each floating element, with ResizeObserver) instead
of hunting DOM classes. Include shadows in the rect. Inside the hole the webview draws the pane's
background color so nothing flashes.

## Work split (two agents in parallel, then integration)

- **E (Etherm side), branch `embed-e`**: `--embed` host mode in `apps/etherm` (new module `embed.rs`
  + the minimum changes in main.rs/view/ui): the protocol above, child panes, holes via SetWindowRgn,
  key forwarding, DPI from the parent's monitor, no foreground/activation tricks. A test harness:
  `etherm --embed-test` (debug only) or a small Rust test binary/script that creates a plain top-level
  window, starts the host as its child and drives the protocol, capturing with PrintWindow. Unit tests
  for protocol parsing. `cargo test -p etherm` green, release build without warnings, normal Etherm
  startup unchanged.
- **T (Ethereon side), branch `embed-t`**: Rust in `apps/desktop/src-tauri/src/etherm.rs` (host
  process lifecycle, stdin writer, stdout reader → Tauri events `etherm-embed`, commands
  `etherm_pane_open/bounds/visible/holes/focus/close/input`, `keys` from prefs), frontend
  `EthermPane.svelte` used by TilePane/WorkspacePane where a member is an Etherm local tab, tab model
  (`engine: "etherm"` or similar on local tabs, persisted in the session), QuickOpen row, the Settings
  choice, the overlay registry and holes, focus/blur, forwarded keys → existing shortcut handlers.
  Develop against a **fake host** (a tiny script or Rust test double speaking the protocol) until E
  lands. `npm run check` 0/0, root `cargo test` green.
- **Integration** (me): merge both into `etherm-embed`, end-to-end in the debug copy of Ethereon,
  bump Etherm 0.5.0 + Ethereon 3.2.0, publish.

## Hard rules for every agent

- Never kill or restart the installed Ethereon (`%LOCALAPPDATA%\Ethereon`, it runs Claude's MCP) or the
  user's Etherm. Stop only processes you started, by PID.
- Test windows never come to the front or take focus from the user (`ETHERM_TEST=1`, no-activate,
  bottom of z-order). Read `~/.claude/projects/C--Users-Martin-Desktop-ComputerScience-Projects-Ethereon/memory/no-focus-stealing.md`,
  `dev-ui-testing.md` and `ether-native-terminal.md` before testing.
- Build with `CARGO_TARGET_DIR` set to `<repo>\target-e` or `<repo>\target-t`; delete it when done.
- Code comments in Spanish, docs in English, UI text in English (DESIGN.md). Themes only via variables.
- Commit often on your branch (message prefix `Etherm embed:`), do not push tags, do not bump versions,
  do not merge into main.

## E status (Etherm side, branch `embed-e`)

**Works** (verified with `apps/etherm/examples/embedtest.rs`: two plain test windows at the bottom
of the z-order, PrintWindow captures checked by eye): `--embed <hwnd>` host; `open` (two panes:
cmd and the default pwsh profile, prompt and `echo hi` drawn), `bounds` (move + resize, also with
fractional rects), `holes` (two rects cut out, the parent shows through), `visible` (hide/show),
`input`, `keys` → `key` events (Ctrl+T, `Ctrl+Shift+Arrows` → `Ctrl+Shift+ArrowRight`;
Ctrl+Shift+T not listed → goes to the shell), `bell` (from a hidden pane), `exit` (code 3),
`title`, `cwd`, `error` (unknown pane, bad chord), `reparent` to another top-level window (same
pane window, shell and scrollback), a pane orphaned by destroying its parent window and brought
back with `reparent` (history intact), `close`, `quit` (exit code 0). Etherm's settings drawer
opens and draws inside a pane. Only JSON lines on stdout (checked). Normal `etherm` startup is
unchanged (captured). `cargo test -p etherm` green (7 new protocol tests), release build without
warnings.

**Numbers** (release, the user's desktop, from writing the op to reading the event):
`open` → `ready` with the host running: median **14 ms** (10 panes, 13–16 ms). First pane right
after starting the host: 200–220 ms (it waits for the graphics card's D3D device, created in the
background at host start; spawn → `hello` is ~28 ms). `reparent` → `ready`: 7–9 ms (also for an
orphan, which gets a new pane window).

**Protocol: additions and exact behavior** (package T must know):

1. From the user's change: `open.parent` (HWND as a number, optional; default the `--embed` one)
   and `reparent {id, parent, rect, visible}`; `ready` is sent again after `reparent`. Holes are
   reset on `reparent` (send the new window's). If an Ethereon window is destroyed with panes in
   it, the panes become orphans (session alive, nothing drawn); `reparent` gives them a **new
   pane window: use the `hwnd` of the latest `ready`**.
2. `open` defaults: `visible` true, `focus` false; `shell` also accepts any Etherm profile id.
   An `open` with an id that exists → `error`.
3. Rects may be fractional; each edge is rounded.
4. The pane draws Etherm's own padding (`window.padding_*`, by default 10/4/4/12 CSS px) and no
   margin, border or bar: send the rect of the box *inside* the TermPane border.
5. `exit.code` is signed (`code as i32`, like `%errorlevel%`); a shell that could not start sends
   `error` and `exit` with -1. Etherm never closes a pane by itself: it shows "<shell> exited with
   code N." until `close` (Enter/Esc do nothing).
6. `focus` event: on a click or when Windows gives the pane focus back, **not** after a `focus`
   op. `title`: only when it changes (the raw OSC title, may be empty).
7. Chords: Ethereon's format (`Ctrl+Shift+T`, `Ctrl+,`, `Win+…`) or Etherm's; exact modifiers;
   `key.chord` is the string as sent, except `…+Arrows`, which reports the arrow pressed. Bad
   chords → one `error` (no id); the valid ones still apply. Do **not** list Ctrl+, / Ctrl+C /
   Ctrl+V / Ctrl+F / Ctrl+Shift+P (Etherm's own). Etherm's tab actions (new tab, close tab,
   next tab, go to tab, new window) do nothing inside a pane: their chords go to the shell unless
   Ethereon lists them.
8. Errors from ops on unknown panes: `error {id, message: "no pane N"}`.

**Known gaps**

- The first pane after a lazy host start waits for the GPU device (~200 ms): start the host when
  Ethereon starts if Etherm is the default for local terminals (as planned). No WARP-first path.
- `focus` op and click-to-focus are implemented (`SetFocus`, `WM_SETFOCUS` → `focus`) but not
  exercised by the harness (it would activate test windows); check in the integration.
- Holes and reparent were verified through `PrintWindow(PW_RENDERFULLCONTENT)` captures (DWM
  composition), not on screen over a real WebView2.
- Modifier key-up is not reported: Ethereon's "move pane, it moves when you let go" gets each
  arrow as a `key` but not the release.
- A GPU reset (driver update) is not recovered in panes (logged on stderr).
- Profiles with their own `[profile.x.appearance]` share one per-thread "look" with the other
  panes (last one published wins until the next config change).
- Taskbar flash, long-command and trigger taskbar notifications are not done by panes (Ethereon
  gets `bell`).
- More than 63 panes: the frame timers past 63 are not waited on (those panes draw on the next
  message).
