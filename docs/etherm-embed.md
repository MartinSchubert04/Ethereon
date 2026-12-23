# Etherm inside Ethereon

How Etherm runs as tabs inside Ethereon (`etherm --embed`): the design and protocol written in
December 2026, and what each side built, measured and left open. The protocol tables are also in
`apps/etherm/README.md` ("Embedded in Ethereon").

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
legal Win32) with one session, no title bar, no tab strip, no window frame, no cover/resize of the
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
| `open` | `id` (u64), `shell` (Ethereon local shell id or null = default), `cwd` (string or null), `rect` [x,y,w,h], `visible` bool, `focus` bool, `settings` bool (optional, default false) | create a pane. `settings`: a pane that shows Etherm's Settings (see "Settings in a tab" below) |
| `bounds` | `id`, `rect` | move / resize (coalesce: only the last per id per tick matters) |
| `visible` | `id`, `visible` | show / hide (tab switched away, workspace member hidden). The first show of a pane waits up to 0.2 s for its design's overlay and its cover, so the first frame seen already has them |
| `holes` | `id`, `rects` [[x,y,w,h]...] (parent client coords) | Ethereon overlays covering the pane: exclude them with `SetWindowRgn` so the webview shows through. Empty list = whole pane |
| `focus` | `id` | give keyboard focus to the pane, only if Ethereon's window is the active one. A hidden pane takes it when it is shown (see "Focus and keys") |
| `blur` | — | Ethereon took focus back (webview); stop drawing the focused cursor. Ignored by the pane that holds the keyboard focus again by the time it arrives. A hidden pane waiting for focus stops waiting |
| `input` | `id`, `text` | type text into the pane's shell (snippets, paste from Ethereon) |
| `keys` | `chords` ["ctrl+t","ctrl+tab",...] | chords Etherm must NOT handle in panes, but forward as `key` events. Sent once after start and whenever Ethereon's shortcut prefs change |
| `close` | `id` | kill the pane's session and destroy its window |
| `detach` | `pipe`, `owner` | before an update: keep the shells, wait for the new Ethereon on `\\.\pipe\<pipe>.ops` / `.ev` (see below) |
| `attach` | — | the update failed: back to stdin only |
| `quit` | — | close everything and exit (also: stdin EOF = quit, unless detached) |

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
| `detached` | `pipe`, `pid` | answer to `detach`: the pipes exist |
| `panes` | `panes` [{id, cwd, title, exited}] | to the Ethereon that connected through the pipes: the panes still alive |

### Updating without cutting the shells

Added in December 2026 so Claude Code sessions in Etherm tabs survive an Ethereon update.
`updater::prepare` (before the installer) sends `detach` to every Etherm host that has panes and
writes the pipes, the hosts' pids and the last pane id into `relaunch.json`. The installer closes
Ethereon; the hosts keep their sessions as orphans. The new version (`etherm::adopt` at startup)
connects to the pipes, checks the server pid, and registers the panes with no window. The saved
session keeps each Etherm tab's pane id (`eid`), so `restoreSession` attaches the same pane
(`reparent`); panes that are not in the session (vault locked at update time) open in new tabs, and a
shell that exited meanwhile closes its tab once it is drawn again. New pane ids start after the old
ones. Several hosts can be alive at once: each pane remembers its host (`Embeds::panes`), new panes go
to the installed version, and an adopted host quits when its last pane closes. If the install fails,
`attach` restores the old behavior. Rehearse it in a debug build with `ETHEREON_TEST=1` by invoking
`update_rehearse` (everything but the installer, then the app exits); start it again and the tabs come
back with their shells. Only Etherm tabs are covered: Ethereon's own xterm tabs and SSH sessions are
still restored as before (reconnected, with the old text).

Shell ids map like `apps/ethereon/src-tauri/src/etherm.rs::shell_args` (powershell, cmd, wsl, gitbash,
pwsh/null = default). If the host process dies, Ethereon shows each pane's "process ended" state with a
Reopen button (like a dropped connection) and restarts the host on demand.

### Focus and keys

Clicking the child focuses it (Windows attaches the input queues of parent and child automatically).
Etherm reports `focus`. Ethereon gives focus with `focus`; when the webview is clicked it takes focus
by itself and Ethereon sends `blur`. Chords listed in `keys` are forwarded, everything else is the
terminal's (Ctrl+C/V/F, Ctrl+, etc. stay Etherm's). Alt+F4 / window keys must reach the top-level window.

How it works now (December 2026, after "Ctrl+Tab to an Etherm tab and typing goes nowhere"):

- **Who decides the window is in front.** `etherm_pane_open` and `etherm_pane_focus` ask Windows:
  the window must be the active window of its thread's input queue (`GetGUIThreadInfo`), and the
  foreground window when this desktop has one (`etherm_focus.rs`). Never Tauri's `isFocused`: tao
  computes it from the top-level window's own `WM_SETFOCUS` / `WM_KILLFOCUS`, and as soon as the
  webview or a pane (both children) takes the keyboard, the top-level gets `WM_KILLFOCUS`, so it is
  `false` while the window is in front. The frontend used it to decide whether to send `focus`, so
  `focus` was almost never sent.
- **Etherm checks again** (`embed.rs`, `focus_plan`): nothing if Ethereon's window is not the active
  one (`GetActiveWindow` of the shared queue; `SetFocus` would activate it), nothing if the pane
  already has focus. A hidden pane does not take focus: Ethereon asks for it as soon as the active
  tab changes, and the pane is shown two frames later (`SHOW_AFTER`, or later while it waits for its
  cover). `SetFocus` on a hidden child works, and the keys would go to a terminal nobody sees, so
  the pane takes it when it is shown, unless another `focus`, a `blur`, hiding or closing it comes
  first. Etherm doesn't report a `focus` event for a `SetFocus` it did for Ethereon, also when the
  `WM_SETFOCUS` arrives with the pane busy and `sync_focus` handles it later.
- **Hiding the pane that has the keyboard** (switching away from an Etherm tab) sends focus to the
  parent window: wry's subclass passes it to the webview (`MoveFocus`), which is right for a
  non-Etherm tab. Switching to another Etherm tab, its `focus` arrives before or after that and wins
  either way (tried with the second pane's `focus` 0 to 25 ms after the hide).
- **Forwarded chords** (`onKey` in `lib/etherm.svelte.ts`): after the chord runs, the keyboard goes
  to the webview only if what is open needs it: a text field, New tab, a menu, dialog, list or the
  Drawer (`takesKeys` in `lib/overlay.ts`). A toast, a tooltip, the drag label or the dev debug
  panel float over the terminal but don't take keys; before, any of them on screen left the
  keyboard in the webview after Ctrl+Tab.
- **Coming back to Ethereon** (Alt+Tab, the taskbar, the global hotkey): Windows gives focus to the
  top-level window on `WM_ACTIVATE`, and wry passes it to the webview. Ethereon subclasses each
  window that has panes (`etherm_focus::track`) and does what the dialog manager does: on
  `WA_INACTIVE` it remembers the `EthermPane` child that had focus; on `WA_ACTIVE` (keyboard
  activation), if that pane is still visible, it gets the focus back and the default (webview) is
  skipped. A window activated while minimized keeps the pane until the `WM_SETFOCUS` that comes
  when it is restored. With a click (`WA_CLICKACTIVE`) the click decides: a click on the pane
  focuses it by itself, and giving it back to the pane on a click in the UI would make the UI react
  to a focus it didn't ask for.
- **Modifiers.** Etherm reads modifiers with `GetKeyState`, and the pane's thread shares the input
  queue (and its key state) with Ethereon's and the webview's (checked: `GetGUIThreadInfo` of the
  Etherm thread reports the same active and focus windows). A Ctrl released while the webview has
  the keyboard is seen by the pane: no stuck modifier after Ctrl+Tab.

**How this was tested.** On a separate hidden desktop (`CreateDesktop` + `lpDesktop`, so nothing on
the user's desktop changes), with the debug Ethereon (not `ETHEREON_TEST`, so its window is the
active one there), the real `etherm --embed` with `ETHERM_TEST=1`, CDP for the webview's keys
and state, `WM_TEST` for keys inside a pane, and a helper on that desktop reading
`GetGUIThreadInfo` (where the keyboard is). Before the fix: a new Etherm tab and Ctrl+Tab to an
Etherm tab left the keyboard in the webview (`isFocused` was `false` with the window active).
After: New Etherm tab, Ctrl+Tab from the webview to an Etherm tab, Ctrl+Tab forwarded from a pane
to another Etherm tab (also with a toast on screen) and to the vault tab, New tab and Esc, lock and
unlock all leave the keyboard where expected. `WM_ACTIVATE` was sent by hand (`WA_INACTIVE` then
`WA_ACTIVE`): the pane keeps the keyboard; with `WA_CLICKACTIVE` it goes to the webview, which is
what every keyboard activation did before; `WA_ACTIVE` with the minimized flag, then the
`WM_SETFOCUS`, gives it back to the pane. A real Alt+Tab or restore from the taskbar was not tried
(it needs the user's desktop).

### Drag and drop

Each pane registers its own OLE drop target (`RegisterDragDrop` on the pane HWND, `dragdrop.rs`);
nothing goes over the protocol. OLE looks for the target from the window under the mouse upwards, so
a pane (a child window above the webview, cross-process) gets the drop before Ethereon's webview, and
in a tiled tab each pane gets the drops over it. A drop over Ethereon's UI, or over a `holes` rect
(the region is cut out, so `WindowFromPoint` returns the webview there), still goes to the webview
and Ethereon's `onDragDropEvent` (TermPane's own drop, SFTP uploads). wry registers its targets
only on the webview's windows, so it never sees the panes. After a drop the pane brings Ethereon's
window to the front (`SetForegroundWindow` of the root, allowed to the drop target) and takes the
keyboard 60 ms later, once Ethereon has handled its activation (and reports `focus`, like a click).

Etherm panes are local shells: an `ssh` run inside one is detected from the shell's process tree
and the drop is refused with a hint. Uploading the files instead (as Ethereon's SSH tabs do with
`termPasteFiles`) would need the vault host behind that `ssh`, which the pane doesn't know.

### Airspace

Ethereon computes, for each visible pane, the rects of its overlays that intersect the pane (menus,
Quick open, dialogs, Drawer, toasts, tooltips, Select lists, approval popups, the titlebar context
menu...) and sends `holes` whenever they change (open, close, move). Use a single registry in the
frontend (e.g. an `overlay` action `use:overlay` on each floating element, with ResizeObserver) instead
of hunting DOM classes. Include shadows in the rect. Inside the hole the webview draws the pane's
background color so nothing flashes.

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
   Ctrl+V / Ctrl+F / Ctrl+Shift+P (Etherm's own), nor Ctrl+Shift+S (Etherm's live settings; no
   Ethereon action uses it by default). Etherm's tab actions (new tab, close tab,
   next tab, go to tab, new window) do nothing inside a pane: their chords go to the shell unless
   Ethereon lists them.
8. Errors from ops on unknown panes: `error {id, message: "no pane N"}`.

**Known gaps**

- The first pane after a lazy host start waits for the GPU device (~200 ms): start the host when
  Ethereon starts if Etherm is the default for local terminals (as planned). No WARP-first path.
- `focus` op and click-to-focus are implemented (`SetFocus`, `WM_SETFOCUS` → `focus`) but not
  exercised by the harness (it would activate test windows). Checked in the integration on a hidden
  desktop (see "Focus and keys").
- Holes and reparent were verified through `PrintWindow(PW_RENDERFULLCONTENT)` captures (DWM
  composition), not on screen over a real WebView2.
- Modifier key-up is not reported: Ethereon's "move pane, it moves when you let go" gets each
  arrow as a `key` but not the release.
- A GPU reset (driver update) is not recovered in panes (logged in `events.log`, see `docs/DEBUG.md`).
- An adopted host keeps running the code of its version. If a newer version renames a config key
  (`[splash]` → `[cover]` in 0.16), the old host reads it as unknown and that setting falls back to
  its default in its panes (a design's overlay disappears). Reopening the tab moves it to the current host.
- Profiles with their own `[profile.x.appearance]` share one per-thread "look" with the other
  panes (last one published wins until the next config change).
- Taskbar flash, long-command and trigger taskbar notifications are not done by panes (Ethereon
  gets `bell`).
- More than 63 panes: the frame timers past 63 are not waited on (those panes draw on the next
  message).

## T status (Ethereon side, branch `embed-t`)

**What works.** Local shell tabs can be Etherm panes (`engine: "etherm"` on the tab, kept in the
saved session; a restored session drops the pane id and opens a fresh pane at the saved cwd).
Settings → Etherm has only "Local terminals open in: Ethereon / Etherm" (`prefs.term.localEngine`;
empty = Etherm when installed) plus the path, or "Not installed". New tab's first row "Etherm",
Ctrl Shift E and the global hotkey's "Open the folder in: Etherm" open an Etherm **tab**. No path
opens a separate Etherm window any more: the tray item, the Open button, "Keep Etherm ready"
(autostart), the tab menu's "Open in Etherm" window, QuickOpen's Ctrl Enter and `etherm_open` /
`etherm_set_ready` are gone. A local xterm tab's menu has "Open in an Etherm tab".

**Settings in a tab** (December 2026). Settings → Etherm → "Open Etherm settings" used to start
`etherm --settings` in its own window; now it opens an "Etherm settings" tab (or goes to the one
already open in that window). The tab is an Etherm pane opened with `open {settings: true}`
(`TermTab.ethermSettings`, kept when the tab moves, tiles or is restored after an update):

- Etherm opens Settings in the pane from the first frame, with Sample on and no cover, like
  `etherm --settings`. Keyboard, mouse, the Cover preview and saving work as in any pane.
- Closing Settings (Esc, its ×, Ctrl ,) hides the pane and sends `exit {code: 0}`: Ethereon
  closes the tab as when a shell ends. Closing the tab sends `close`, which also saves any change
  still waiting to be written.
- The shell under it never shows. Its `cwd` does not rename the tab.
- `etherm --settings` still opens the standalone window for anyone who runs Etherm by itself.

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
  - Ethereon sends `focus` only while its window is the active one, on tab change or focus handed
    back from the UI; on activation with the keyboard the pane that had focus gets it back. It never
    sends `focus` to steal focus from another app (see "Focus and keys").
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
- The `focus` op was not verified on screen at first: the test window is never active, so Ethereon
  never sends `focus`. It was later verified on a hidden desktop, where the test window is active
  (see "Focus and keys"). Click-to-focus was verified (posted click → `focus` event → the pane
  becomes active).
- The card's rounded corners are square under the pane (the child window is a rectangle).
- Etherm's background is its own theme's, not Ethereon's `--term-bg`.
- No dimming of Etherm panes behind scrims.
- A move-pane chord whose modifiers are released before the webview takes focus commits on the next
  mouse move or key, not on release.
- The highlight toggle and other xterm-only tab menu items are hidden for Etherm tabs. Find (Ctrl F),
  copy/paste and zoom are Etherm's own inside the pane.
- Not tested: workspaces with Etherm members (the code path is the same EthermPane), restoring a
  session after an update with Etherm tabs, multiple monitors with different DPI.
