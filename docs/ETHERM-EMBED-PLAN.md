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

## T status (Ethereon side, branch `embed-t`)

**What works.** Local shell tabs can be Etherm panes (`engine: "etherm"` on the tab, kept in the
saved session; a restored session drops the pane id and opens a fresh pane at the saved cwd).
Settings → Etherm has only "Local terminals open in: Ethereon / Etherm" (`prefs.term.localEngine`;
empty = Etherm when installed) plus the path, or "Not installed". New tab's first row "Etherm",
Ctrl Shift E and the global hotkey's "Open the folder in: Etherm" open an Etherm **tab**. No path
opens a separate Etherm window any more: the tray item, the Open button, "Keep Etherm ready"
(autostart), the tab menu's "Open in Etherm" window, QuickOpen's Ctrl Enter and `etherm_open` /
`etherm_set_ready` are gone. A local xterm tab's menu has "Open in an Etherm tab".

- Panes work in plain tabs, tiles (TilePane, `bare`) and workspaces. The tab strip, Ctrl T, rename,
  folder-name titles from `cwd`, tab switching (hidden with `visible`) and moving panes inside a
  tile (same `id`, no restart) all work.
- `exit` closes the tile, member or tab, like closing a local tab by hand (a locked tab stays and
  shows "The shell ended."). If the start fails (`error`, then `exit -1`), the tab stays with the
  error and a Reopen button.
- If the host dies, panes show "Etherm stopped." and Reopen starts a new host.
- **Windows:** a dragged-out tab (new window or another window) keeps its shells.
  `etherm_pane_handoff` sends `reparent` (hidden, parked) to the target window before the source
  window can close; the target's EthermPane then sends `reparent` with the real rect.
  - A window destroyed with panes inside sends `close` for them.
  - A window whose page reloads closes the panes it held (`etherm_window_reset`), except panes being
    handed to it.
  - Holes are resent after every `ready`.
- **Airspace:** `use:overlay` / `addOverlay` on QuickOpen, the tab menu, the drag ghost, the tile
  drop hints, Confirm, Drawer, HostKeyPrompt, Select lists, tooltips, toasts, the floating sidebar,
  the file panel's context menu and the dev debug panel. Rects include the box-shadow extent and are
  sent as `holes` whenever they change. Scrims are not holes, so Etherm panes are not dimmed behind
  dialogs.
- **Focus:**
  - Etherm's `focus` event makes that pane the active tile/member/tab and closes open menus and
    New tab.
  - Ethereon sends `focus` only while its window is the active one, on activation, tab change or
    focus handed back from the UI. It never sends `focus` to steal focus from another app.
  - The webview's window `focus` event sends `blur`.
- **Keys:** `keys` lists the shortcuts that keep working inside a pane, in Settings' own format:
  - New tab, New local, New Etherm tab, Close tab anywhere, Next / Previous tab, Lock and
    Ctrl 1–9;
  - Close tab, unless Ctrl W goes to the shell;
  - Next pane and Move pane (`…+Arrows`), only when the active tab has several panes.
  Ctrl , / C / V / F and Ctrl Shift P are never sent (`etherm.rs` filters them). A `key` event is
  replayed as a synthetic keydown on the pane, so the usual handlers run. Etherm doesn't report
  modifier releases, so after a move-pane chord the webview takes focus to see them, and the move
  also commits on the next pointer move or non-arrow key.
- **Startup:** with Etherm as the local engine, the host starts when the main window loads (before
  unlock), so the first pane costs ~15 ms instead of ~200 ms.

**Implementation notes for the integrator.**
- **One host per Ethereon process.** It is started with `--embed <main or calling window HWND>`
  (decimal), and every `open` carries `parent`.
- **Ids.** Pane ids come from Rust (an `AtomicU64`), so they are unique across windows. Rust keeps
  id → window label, routes events with `emit_to(label, "etherm-embed")`, and drops pane commands
  from a window that doesn't own the pane.
- **Host death.** When the host dies, Rust emits a synthetic `{ev:"gone", last}`: panes with
  `id <= last` are dead.
- **Shells.** Ethereon's local shell ids pass through (`pwsh`, `powershell`, `cmd`, `wsl`,
  `gitbash`). "default" sends `null`.
- **Rects** are the box inside the card border, with no padding (Etherm draws its own).
- **Debug-only switches.** `ETHEREON_ETHERM=<exe>` overrides the Etherm path, and
  `ETHEREON_TEST=1` stops the debug Ethereon's windows from ever activating or coming to the front
  (`window_test_mode`).

**How it was tested.**
- `cargo test` at the root is green (new `etherm.rs` tests: JSON Lines ops, event parsing and
  routing, EOF, chords, window ownership, reload orphans). `npm run check` shows 0 errors and 0
  warnings.
- The debug copy of Ethereon was driven over CDP with `ETHEREON_TEST=1` and `ETHERM_TEST=1`. The
  user's foreground window never changed.
- **Against the fake host**
  (`cargo build -p ethereon --example fake_etherm`, then `ETHEREON_ETHERM=<target>\debug\examples\fake_etherm.exe`):
  - open, cwd → title, holes (QuickOpen and its shadow), tab switching, Ctrl Tab and Ctrl T from
    inside the pane;
  - exit, crash → "Etherm stopped." → Reopen;
  - tiles, keyboard pane move with the commit fallback, click to focus;
  - a tab to a new window and back, closing a window with panes, page reload.
- **Against E's real `etherm.exe --embed`** (debug build, `ETHERM_CONFIG_DIR` in a scratch folder):
  - tiles with two live pwsh panes, cwd titles, holes, Ctrl T and Ctrl Shift Arrows forwarded
    (through E's `WM_APP+20` test key);
  - a tab moved to a new window and back with sessions and scrollback intact;
  - closing a window with panes (the orphans' shells end), `exit 3` closing the tab.

**Gaps.**
- The `focus` op and Windows restoring focus were not verified on screen: the test window is never
  active, so Ethereon never sends `focus`. Click-to-focus was verified (posted click → `focus` event
  → the pane becomes active).
- The card's rounded corners are square under the pane (the child window is a rectangle).
- Etherm's background is its own theme's, not Ethereon's `--term-bg`.
- No dimming of Etherm panes behind scrims.
- A move-pane chord whose modifiers are released before the webview takes focus commits on the next
  mouse move or key, not on release.
- The highlight toggle and other xterm-only tab menu items are hidden for Etherm tabs. Find (Ctrl F),
  copy/paste and zoom are Etherm's own inside the pane.
- Not tested: workspaces with Etherm members (the code path is the same EthermPane), restoring a
  session after an update with Etherm tabs, multiple monitors with different DPI.