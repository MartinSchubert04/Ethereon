# Interface debug mode

A panel to see what's going on with tabs and terminals when something looks wrong and can't be
reproduced in a regular browser (WebView2 issues). It lives in `apps/desktop/src/lib/debug.svelte.ts`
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
| `graphics device lost: Present 0x..., reason 0x...` | the GPU device was removed or reset (TDR, driver update). Not recovered: reopen the tab |

A tab whose overlay is missing tries again by itself while the cover is on screen: GPU failures
(no video memory with a game open, a lost device) every 1, 2, 4... up to 60 s; read or compile
errors three times (1, 2, 4 s), then not until the design's files change.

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

