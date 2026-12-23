# Interface debug mode

A panel to see what's going on with tabs and terminals when something looks wrong and can't be
reproduced in a regular browser (WebView2 issues). It lives in `apps/ethereon/src/lib/debug.svelte.ts`
and only shows up with `npm run dev` (or in the installed app with `localStorage["ethereon.debug"] = "1"`).
In a release it does nothing.

## Running it alongside the installed app

With `ETHEREON_DATA_DIR`, the test copy uses a different vault and doesn't hand off to the already open instance
(single-instance is skipped, see `src-tauri/src/lib.rs`). With `ETHEREON_PORT`, the MCP listens on
another port. From the repo root:

```powershell
$env:ETHEREON_DATA_DIR = "$env:TEMP\ethereon-dev"; $env:ETHEREON_PORT = 47399; npm run dev
```

It asks you to create a password (new, empty vault). To test terminals, "This PC" is enough (`Ctrl T`).

## The panel

Bottom right:

- **Mark (F9):** logs "se ve mal" ("looks wrong") with the full state of every terminal.
- **Redraw:** redraws every terminal. If this fixes it, it's a painting problem.
- **Copy / Clear:** copies or clears the log.
- **Switches** `capture`, `focus`, `tips`, `webgl`: each one turns something off to isolate a cause
  (each button's tooltip says what it does). They're saved in `localStorage["ethereon.dbgsw"]`.
- At the top, live, each visible terminal: size, rows x columns, WebGL, how many times it drew and
  how long ago, its canvases (with the middle color of the 2D ones) and which element sits on top of the center.

It logs on its own: pressing, dragging, dropping and clicking on tabs; which tab is visible; when a
terminal gains or loses focus; row and column changes; window focus, size and visibility;
WebGL context loss; and JavaScript errors (`error`, `unhandledrejection`,
`console.error`). To log something else: `dbg("qué pasó", datos, true)` (with `true` it takes snapshots of the
state at 80 ms and at 700 ms).

## The log in a file

Everything the panel logs also goes to `target/ui-debug.log`, through vite's live reload
channel (the CSP doesn't allow `fetch`; see the `debugLog` plugin in `vite.config.ts`). That way it can be read without
copying and pasting. Playwright tests against the same vite also write there.

## Solved cases

- **Black terminal on losing focus** (click on the current tab, dragging a tab):
  it only happened with a Sixel image on screen (the athanor engraving). The image addon
  drew on a `desynchronized` canvas and WebView2 left the terminal black. Fixed in
  `vite.config.ts` (`imageCanvasSynchronized`). What revealed it: the `focus` switch, and that the
  draw counter didn't go up on losing focus only when there was an image.

# Ethereon: the error log

Errors (a failed update, the MCP port taken, a panic) go to `ethereon.log` in the data folder
(`%APPDATA%\app.ethereon.ssh`), which rolls over to `ethereon.old.log` at 256 KB. It is plain text and an
agent could read it, so never log commands, addresses or credentials. See `src-tauri/src/logfile.rs`.

In a release build with the real vault the `WEBVIEW2_*` variables (remote debugging, user data folder)
are ignored. A test copy with its own `ETHEREON_DATA_DIR` still takes them.

# Etherm: the events log

Something that goes wrong hours into a long-running Etherm host (a design's overlay that stops
showing, a lost graphics device) usually can't be reproduced from a fresh process. Etherm keeps a small
log of those events in `%LOCALAPPDATA%\Etherm\events.log` (`<ETHERM_CONFIG_DIR>\events.log` when that
is set, so tests never touch the user's). It lives in `apps/etherm/src/events.rs`.

- One line per event: local time, pid, Etherm version, what happened. Every Etherm process (each
  `--embed` host, standalone windows) appends to the same file, so old and new hosts show side by side.
- At 256 KB it moves to `events.old.log` and starts again (two files at most).
- No secrets: design names, compiler errors, file paths of designs, Direct3D codes and unknown config
  key names. Never terminal text or commands.
- With `ETHERM_TEST=1` each line also goes to stderr.

What it records:

| Line | Meaning |
|---|---|
| `embed host started` / `embed host adopted by a new Ethereon, N pane(s)` | which version each host runs. An adopted host keeps the code of the version that started it, for as long as one of its panes lives |
| `config: N key(s) this version does not know: ...` | `etherm.toml` / `etherm.json` have keys this version can't read: typos, or a newer Etherm saved the file. Those settings fall back to their defaults in this process |
| `overlay <design>: off, the config no longer asks for it` | a tab that was showing a design's overlay dropped it because of a config change. The cover text already in the grid stays, without its drawing |
| `overlay <design>: failed (try N, tries again in S s): ...` | the overlay could not be loaded, compiled or put on the GPU. Logged the first time and whenever the error changes |
| `overlay <design>: on after N failed tries` | a later try worked |
| `overlay <design>: prewarm failed: ...` | the host's early load at startup failed (the tab tries on its own) |
| `graphics device lost: Present 0x..., reason 0x...` | the GPU device was removed or reset (TDR, driver update). Etherm makes a new one and draws again |
| `graphics device back: the window draws again` | one per tab or window, after the line above |
| `overlay <design>: was on when the graphics device hung` | Etherm's own drawing hung the GPU. After two, that design's overlay stays off until Etherm restarts |
| `cover: not ready after 5 s, the shell started without it` | building the cover got stuck (a network drive, a system query). That tab has no cover |
| `shader warm-up: N shader(s) compiled in the background in S s` | the background pass (`cover/warm.rs`) compiled N shaders that were not in the cache. Not logged when everything was already there |

A tab whose overlay is missing tries again by itself while the cover is on screen: GPU failures
(no video memory with a game open, a lost device) every 1, 2, 4... up to 60 s; read or compile
errors three times (1, 2, 4 s), then not until the design's files change.

## Etherm: the shader cache and the background warm-up

Compiled design shaders live in `%LOCALAPPDATA%\Etherm\shader-cache` (`cover/shader_cache.rs`), one
`<sha256>.dxbc` per shader, up to 64 MB, least recently used out first, never what the running process uses
or the chosen design's. Deleting the folder is always safe: shaders compile again.

To test anything that compiles designs without touching the user's cache or designs, point
`ETHERM_CONFIG_DIR` at a scratch folder with **copies** of `designs\` and `etherm.toml`: the cache then goes
to `<ETHERM_CONFIG_DIR>\shader-cache` and the events log next to it. Unit tests use a temp folder per
process. Delete `<ETHERM_CONFIG_DIR>\shader-cache` for a cold start.

- `cover/warm.rs` compiles every design in every render mode in the background: 5 s after the overlay
  starts loading at startup, at once when Settings opens, and 2 s after anything changes in `designs\`.
  One shader at a time, lowest thread priority and EcoQoS, and it waits while a tab is compiling, while the
  CPU is over 50% busy, while a full-screen app runs and in battery saver. One process at a time (a named
  mutex per cache folder), so Ethereon's host, a standalone window and the spare don't repeat the work.
- When a tab needs a shader the background is compiling, it waits for that compile instead of starting
  another, and the background thread is raised to normal priority for it.
- A tab's compile waits 0.3 s before starting; if by then no tab wants that design any more (Settings moved
  on to the next one), it doesn't start. One that already started goes on at the lowest priority.
- `ETHERM_STARTUP_TRACE=<file>` marks `overlay-load`, `overlay-read`, `overlay-uploaded` and
  `overlay-installed` (`-late` when it fades in), which is how the timings in
  [etherm-perf.md](etherm-perf.md#shader-warm-up) were taken.
- How long each design's shaders take to compile, with each D3DCompile flag:
  `$env:ETHERM_CONFIG_DIR = "<scratch>"; cargo test -p etherm compile_bench -- --ignored --nocapture`.

## Solved case: the cover without its drawing in an old tab

A tab showed the panel text of the `gargantua` cover but nothing from its overlay (no black hole, no
Earth counter, only the faint column of marker cells at the left of the art), and the Settings cover
preview in that tab said there was no cover. Fresh processes worked. The tab lived in an embed host
started at 06:00 with Etherm 0.13, adopted across the updates since then (`detach`, see
`docs/etherm-embed.md`). 0.16 renamed `[splash]` to `[cover]` and rewrites the file with the new name
on save; 0.13 doesn't know `[cover]`, so on the next config reload its cover settings went back to
the defaults (no design) and the overlay was dropped. Reproduced with a 0.13 build, an `[splash]` config
and a swap to `[cover]`. Fix: reopen the tab (the new pane goes to the current host; the old host
quits with its last pane). The events log now shows this as `config: ... does not know: cover`
followed by `overlay gargantua: off`.

