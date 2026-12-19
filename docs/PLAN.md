# Plan

Ethereon's build plan. Each stage has what it delivers, how it's verified and what state it's in.
The original spec is in [spec.md](spec.md).

## Goal

A Termius-style SSH manager that also serves as a gateway for agents. The app is the only one that has
the credentials and the one that opens the connections. The agent (Claude Code over MCP) asks "run this command
on host X" and receives only the output, already masked. The person uses the same app as an SSH client,
with its own terminal.

**Done means:** `cargo test` passes, the spec's acceptance tests pass against real SSH
servers (`tests/ssh-fixture`), `npm run check` gives no errors or warnings, and with the window closed
a single small process remains in the tray that keeps serving the agent.

## Stages

| # | Stage | Delivers | Verification | Status |
|---|---|---|---|---|
| 1 | Vault, hosts, `run`, masking and audit | `crates/ethereon-core`: `vault`, `model`, `ssh`, `mask`, `audit`, `mcp`, `broker`. Bastion jumps, TOFU fingerprints, sudo via stdin, connection pool, auto-lock, master switch, per-device tokens | 20 unit tests. `tests/acceptance.rs` against two containers (bastion + internal): the spec's 5 tests, plus MCP over real HTTP | Done |
| 2 | Rules and approvals | `shell` (parser for pipes, `;`, `$( )`, backticks, `sh -c`, `eval`, `find -exec`, `sudo`, `xargs`, braces), `policy` (inspect, approval, free, no agent; global list; time, output and commands-per-minute limits), approval queue with approve, reject and edit | `shell` and `policy` tests. Edited approval tested from the interface with sudo and a jump | Done |
| 3 | Server mode for multiple PCs | Headless `ethereon-server` binary with the same `Broker`; HTTPS (rustls) with its own or a Let's Encrypt certificate; minimal web interface or the desktop one connected remotely to unlock and approve; push to the phone (ntfy) | See "Stage 3" below | Pending. Already there: per-device tokens with expiry, allowed hosts and immediate revocation; the MCP transport is HTTP |
| 4 | Full interface with terminal | Svelte 5: Termius-style hosts by group, keychain, rules with "test a command", approvals, agents, audit with verification and export, settings. xterm.js terminal over PTY. Four themes (Default, Warp, Poolsuite FM, Haze) with 25 palettes. Custom title bar with Termius-style tabs, keyboard shortcuts, and the window comes back with the same position, size and maximized state. Import `~/.ssh/config`, key files and Bitwarden; export OpenSSH (Termius), Bitwarden, CSV, JSON and encrypted backup | `svelte-check` clean. Screenshots of each view and of the four themes driving the WebView through DevTools. Terminal tested through the bastion | Done |
| 5 | Publishing | GitHub repo, CI (`desktop.yml`: tests, types and build), Release by tag with signed installer and automatic updates (`updater.rs`) | The first push runs the full CI | Done. The `TAURI_SIGNING_PRIVATE_KEY` secret is loaded and releases publish `latest.json` |
| 6 | Serial console | `serial.rs`: second transport (console cable for switches, APs, routers). `Host::transport` (SSH or Serial, old vaults are read as SSH) with port, baud rate, 8N1, prompt pattern, timeout and login and `enable` credentials. Prompt-based `exec` (no exit code: reads up to the prompt, discards the echo, answers `--More--`), one port per host shared between the terminal and the agent, closed on lock. Same rules, approvals, masking and audit; base read-only list for network gear (`show`, `display`, `get`...), replaceable by the host's or group's. Form with SSH / Serial selector and port list; raw terminal | `serial` tests on a fake in-memory port (prompt, pagers, login, `enable`, timeout, truncation) and an end-to-end one in `broker` (login + `enable` + masked command, read-only, no port in `list_hosts`). **Not tested with real hardware**: see "Pending" | Code done; still needs testing with a cable |
| 7 | Etherm, native terminal | `apps/etherm`: Win32 window + ConPTY + `alacritty_terminal` + a refterm-style Direct3D 11 renderer (glyph atlas, one pixel shader). PowerShell, Git Bash, WSL, cmd. The user's athanor style with live reload, Sixel, output highlighting, links, search, zoom, performance panel. See [apps/etherm/README.md](../apps/etherm/README.md) | Unit tests (`cargo test -p etherm`). Screenshots of the cover, PSReadLine colors, highlighting, selection, links, Unicode/emoji/Nerd icons, Git Bash, WSL with `less`. 16.5 MB `type`: 10.2 s vs 11.5 s in Windows Terminal, 93 vs 129 MB | Phase 5 done (tags `etherm-v0.5.0`, `v3.2.0`): Etherm runs as tabs inside Ethereon (`etherm --embed`, one host per Ethereon, panes as child windows); waiting for the user's test |

### Pending

Ordered by how much they contribute versus how much they cost.

| What | Stage | Notes |
|---|---|---|
| Test the serial console with a real device | 6 | It was written without hardware: plug a cable into a switch and check (a) the port list and the raw terminal, (b) the agent's `run` with login, `enable` and `--More--`, (c) that typing in the terminal while the agent runs a command doesn't break it (they share the port; the agent's command takes the turn but the person's keystrokes also get through), (d) keystroke latency on Windows (the port handles one operation at a time: a write waits up to 50 ms for the ongoing read, `serial::READ_WAIT`). Whatever doesn't fit a device (odd prompt, different pager) is fixed in `serial::PAGERS` or with the host's prompt pattern |
| Serial console: have the terminal warn if the automatic login failed | 6 | On connect, `test_host` attempts the login and `enable` (`serial::ready`) and the console opens anyway even if there's no prompt (device off, booting); today the reason only ends up in "Show logs" |
| Serial console: commands that ask for confirmation (`reload`, `write erase`) | 6 | They hit the timeout. If needed, a list of answers to prompts (`[confirm]` → Enter) configurable per host |
| Change capsules on network gear (serial): config diff and restore over TFTP | 6 | Not built: capsules only follow SSH hosts. On a switch the "file" is the running config: `show running-config` before and after, and a restore through the TFTP server in Network. Needs the serial console tested first |
| Commit confirmed with a real firewall | 2 | The firewall path (save the rules, restore them on revert) is only unit-tested as script text: the test containers have no `iptables`/`nft` and no `NET_ADMIN`. The automatic revert was tested end to end with an sshd `DenyUsers` lockout (`tests/safety.rs`). Try it on a VM with `iptables -I INPUT -p tcp --dport 22 -j DROP` |

### Etherm, a native terminal

The idea: a terminal of my own called Etherm that opens like PowerShell does today, runs PowerShell and
bash (Git Bash, WSL, cmd too), and is highly optimized like refterm (Casey Muratori's "How fast should an
unoptimized terminal run?"), and adds what good custom terminals have: output highlighting, links, search.

Phase 1 (Win32 window, ConPTY, `alacritty_terminal`, Direct3D 11 renderer with a glyph atlas and one pixel
shader, Sixel, highlighting, links, search, zoom, performance panel; 16.5 MB `type`: 10.2 s vs 11.5 s in
Windows Terminal) and phase 2 were built on the `etherm` branch; phase 3 merged it into `main`. Phase 2 (December 2026):

- Looks like the user's PowerShell inside Ethereon (Neovim theme): Ethereon's title bar with tabs and the
  bordered panel (`chrome.rs`), one shell per tab (`session.rs`), `#0c0c0c` with JetBrains Mono 14 px
  embedded, xterm-like cell metrics and box/block glyphs (`glyphs.rs`).
- The athanor cover is drawn by Etherm itself (`cover.rs`, `sysinfo.rs`), byte for byte what
  `splash.ps1` prints, before the shell exists; pwsh starts below it.
- Startup: 113 ms to cover on screen vs 1962 ms for Windows Terminal + pwsh (17x), prompt 1275 vs 2219 ms;
  with a spare waiting (`etherm --resident`) 34 ms and 102 ms (58x, 22x). 100x is not reachable by a new
  process on this machine: `CreateProcess` alone takes 33 ms. Full method and proof in
  [etherm-perf.md](etherm-perf.md).

Phase 3 (December 2026, measured on the desktop: i5-12600KF, local session, 143 Hz, AC):

- Global hotkey (Ctrl+Alt+T, `~/.config/etherm/hotkey` or `ETHERM_HOTKEY`) answered by the spare
  (`hotkey.rs`): it re-presents the window it already built, no process is created. Against Windows
  Terminal + pwsh (438 / 1231 / 1456 ms): window 3.4 ms, cover 3.6 ms (342x), prompt on screen 3.6 ms
  (399x), prompt plus a typed key 13.9 ms (105x; p90 84x, most of it is pwsh's own echo). Without the
  hotkey a new process still can't pass ~19x for the first frame (23 ms to `main`). Second-machine
  section in [etherm-perf.md](etherm-perf.md).
- Normal start: WARP (software Direct3D) for the first frames while the GPU device is created (the
  NVIDIA device takes ~190 ms): first frame 203 → 58 ms.
- `etherm --autostart=on|off` registers the spare at logon (HKCU Run). Not enabled.
- Shell-integration marks (OSC 133, from oh-my-posh's `shell_integration`): a gray/green/red line
  by each prompt and on the scrollbar, Ctrl+Up/Down jump between prompts, a click selects the output.
- Underline color (SGR 58/59), tabs reordered by dragging.
- Fixed: `splash.ps1` took `[Math]::Min(1, $x)` as integers (every day lasted 12 h), and `cover.rs`
  copied it; test runs and the spare's minute refresh no longer advance the engraving playlist.

Phase 4 (December 2026): everything configurable from inside Etherm, with the change visible in the
tab. Design in [etherm-settings.md](etherm-settings.md), what each setting does in the README.

- `~/.config/etherm/etherm.toml` (TOML, only what differs from the defaults, comments kept, live
  reload). With no file Etherm is pixel-identical to `etherm-v0.3.0` and starts as fast (config 0.09 ms,
  on a thread).
- Settings drawer over the live tab (Ctrl+,): search, undo / redo, revert all, auto-save, Compare (F2),
  a Sample screen, keys, profiles, scheme import (Windows Terminal, iTerm2, base16, Ghostty,
  Alacritty). Command palette (Ctrl+Shift+P) that previews schemes and fonts while arrowing.
- Appearance: fonts and their OpenType features, cursor, minimum contrast, margins, scrollbar,
  opacity / Acrylic / Mica, tab extras; per profile except the window's own settings.
- Output: highlight groups and user regex rules, a network profile, hints (Ctrl+Shift+Space), smart
  selection, paste warnings, links rules, bell, command durations by the prompt, triggers that never
  run anything.
- Shell: PSReadLine page (starts from the profile's own values: palette colors, inline / list
  predictions, the Ctrl+F toggle), prompt editor on a copy of the athanor oh-my-posh theme, applied
  live to idle tabs. The profile gets one marked block through "Connect to my profile" (diff, backup).
- Global hotkey can also drop the window down from the top (dropdown mode).

Phase 5 (December 2026): Etherm inside Ethereon. Design, protocol and gaps in
[etherm-embed.md](etherm-embed.md).

- Local shell tabs (pwsh, PowerShell, cmd, Git Bash, WSL) are drawn by Etherm when Settings → Etherm →
  "Local terminals open in" is Etherm (the default when installed); New tab's first row is Etherm.
- One `etherm --embed` host per Ethereon process, started with Ethereon; each pane is a child window of
  the Ethereon window it lives in. Open → first frame 14 ms; moving a tab to another window keeps the
  shell (`reparent`, 8 ms). Ethereon's overlays cut holes in the panes, its shortcuts are forwarded.
- Ethereon no longer opens a separate Etherm window: standalone Etherm is its own exe.

Phase 6 (December 2026): designs, so a new look needs no release. How to write them in
[etherm-designs.md](etherm-designs.md).

- A design is a folder (`design.json`, images, HLSL): the cover in layers, images that change with a
  transition drawn by a shader, and shaders over the whole terminal. Edits show in the open tabs.
- First one: [`apps/etherm/designs/ethereon`](../apps/etherm/designs/ethereon), athanor's layout with
  engravings that turn to dust into the next one, and a cat that lives at the bottom of the terminal.
- An overlay can hear what the PC plays (WASAPI loopback, only while one that asks for it is on screen).
- `etherm --check-design` draws one to PNG files and lists its problems without opening a window.

| Next | Notes |
|---|---|
| Test | Use it as the main PowerShell for a day: typing feel, tabs, search, zoom, `theme`, `etherm wsl` with vim / htop, the hotkey with `etherm --resident`. Decide whether to keep the spare at logon (~310 MB) |
| The other machine | The work notebook's profile and `splash.ps1` have the phase 2 changes, not phase 3's (Math fix, the Etherm cache fix for oh-my-posh's session id). Phase 4: press "Connect to my profile" in Etherm's settings there |
| Startup leftovers | The spare's memory (~310 MB, not trimmed); fewer WARP frames before the switch (the prompt arrives 18 ms later with WARP); oh-my-posh cost per prompt; EcoQoS still on `oh-my-posh.exe` |
| Embed leftovers | The `focus` op and focus restored by Windows not checked on screen; square corners under the pane; Etherm background is its own theme; panes not dimmed behind dialog backdrops; not tested: workspaces with Etherm members, session restore after an update, mixed-DPI monitors; GPU reset not recovered in panes |
| Settings leftovers | No slide animation for the dropdown; no folder picker for start folders; prompt segment edits are not in undo; a custom prompt costs ~100 ms at startup (a second `oh-my-posh init`); background image not built (an overlay shader can draw one) |
| Later | SSH hosts from the vault (through Ethereon, never a credential to Etherm), tab context menu, splits, default terminal (`ITerminalHandoff`), IME position, UI Automation, cover image stripes when narrowing (reflow) |
| Releases | Ethereon's installer (`v*`, `desktop.yml`) ships `etherm.exe` next to `ethereon.exe`; `etherm-v*` tags (`etherm.yml`) publish `Etherm-X.Y.Z-setup.exe` (NSIS, `apps/etherm/installer`) and a portable zip, never marked as the repo's latest release (Ethereon's updater reads `releases/latest`). Both installers replace a running Etherm's files by renaming them aside and restart the resident one when autostart points to their folder. Still to check with the first real tags: the runner's NSIS and the bundled `etherm.exe` |

### Stage 3, how to approach it

1. `apps/server`: a `main.rs` that creates a `Broker` with a `Notifier` that logs and sends push, and serves
   `mcp::router` behind `axum-server` with rustls. Nothing new in `ethereon-core`.
2. Remote unlock: a `/ui` endpoint separate from the MCP one, with its own admin token and
   only from the internal network or a tunnel (Tailscale). Never from an agent's token.
3. The desktop app gains a "connect to a broker" mode: the same views, but the commands
   go over HTTPS instead of IPC. That's why the interface commands are thin and logic-free.
4. On the server, the vault can use the master password at startup (requested by the remote
   interface) instead of DPAPI.

## Decisions

| Decision | Discarded alternative | Reason |
|---|---|---|
| Taint guard: remember the addresses, domains and SSH keys each output brought, per device, and ask when a later command sends or fetches with one | Scanning outputs for injection phrases only | A planted instruction can be worded any way; what it needs in the end is an address or a key to reach out with, and Ethereon sees both the output and the command |
| Taint memory kept across vault locks and agent access off | Clearing it with the approvals and inspect windows | Clearing permissions on lock is safe; clearing a protective memory is not: the agent still has the planted text in its context after autolock |
| Change capsules copy the files on the server (`/var/tmp/ethereon-<id>`, 700) and only the masked diff travels | Copying the files to this PC | File contents are output like any other: they would have to be masked, and a masked copy cannot be restored |
| Commit confirmed: a revert armed on the server before the command, disarmed by a fresh SSH login | Ethereon reverting after a failed check | If the command cut the access, Ethereon can no longer reach the server to revert it |
| Learned rules read only signed audit lines that verify | Reading every audit line | The audit is a plain file the agent could append to; an unsigned line could teach a rule |
| Rules that run without asking never cover sudo | Letting the person decide per rule | One broad `mkdir -p` learned from user-level approvals would silently run as root |
| Etherm draws the athanor cover natively and feeds it to the emulator before spawning the shell; the profile skips its own cover under `TERM_PROGRAM=Etherm` | Letting `splash.ps1` draw it | The script runs after .NET, oh-my-posh and the profile: ~2 s. Natively it costs ~3 ms and is in the first frame. ConPTY's `INHERIT_CURSOR` puts the shell below it |
| Etherm copies Ethereon's Neovim theme (the user's reference), athanor's PxPlus style stays behind `ETHERM_STYLE=athanor` | Athanor's PxPlus look | The screenshot the user asked to match is Ethereon with the Neovim theme |
| Fonts embedded in the exe (JetBrains Mono, Symbols Nerd Font Mono) and box/block glyphs drawn in software like xterm's customGlyphs | Installed fonts | The look doesn't depend on what's installed; the pixel clock, sigil and bars are seamless |
| Startup work in parallel (shell thread first, Direct3D and atlases on a thread), shaders compiled in `build.rs`, EcoQoS off for the shell | Sequential init | 248 → 113 ms to the first frame; the background pwsh ran ~3x slower under EcoQoS |
| Designs are data plus HLSL compiled when used, in the user's folder | Plugins (DLL, WASM) or more built-in options | A shader can draw anything and cannot touch files, the shell or the network; every built-in option needs a release. The risk is a shader that hangs the graphics card: hence `--check-design`, in its own process |
| Optional spare (`etherm --resident`): a hidden, ready Etherm with pwsh at its prompt takes over the next launch | An instant prompt drawn from a cache | The cached prompt shows stale time and git status; the spare shows the real one in ~100 ms. Opt-in because it costs ~310 MB |
| Etherm: global hotkey registered by the spare, which re-presents its pre-built window | Opening a new process faster | Creating any process costs 23 ms here (33 ms on the notebook): 100x needs no process on the hot path |
| Etherm: first frames with WARP, then the GPU device | Waiting for the hardware device | Creating the NVIDIA device takes ~190 ms; WARP ~44 ms, with no blank frame at the switch |
| Etherm: prompt marks from oh-my-posh's `shell_integration` | Emitting OSC 133 from the profile | The theme already knows where the prompt starts and ends; the profile stays as it was |
| Exit with `TerminateProcess` | Normal process exit | A DLL sometimes hung on unload and left unkillable processes that locked `etherm.exe` |
| Etherm: the default is a plain modern shell with no cover; the athanor look is a preset | Following athanor's files when they exist | That look is the user's own; a default has to make sense on any PC |
| Etherm: the cover preview is the real grid of a new window, shrunk in the pixel shader | Drawing the cover straight into the open tab, or a smaller grid | The tab has the user's work in it, and with fewer columns the layout would not be the one that opens |
| Etherm: `alacritty_terminal` for the emulation | Writing a VT parser and grid | The renderer is the part worth owning; a complete, tested xterm emulation is months of work |
| Etherm: Direct3D 11 + DirectWrite, one full-screen pixel shader over a cell buffer (refterm) | wgpu, or Direct2D drawing text runs | No per-glyph geometry, no breaks per color: the frame cost does not depend on the content (0.3 ms) |
| Etherm: Sixel stored as private-use cells (plane 16) carrying the image id in the foreground color | A separate image list anchored to lines | The image scrolls, goes to history and is erased with the text without tracking anything. Plane 15 is taken by Nerd Font's Material icons |
| Etherm: answer DA1 like Windows Terminal (`61;4;22`) | `alacritty_terminal`'s VT102 answer | ConPTY strips every color if the terminal does not report color (22) |
| Etherm: frames paced to the monitor refresh with a high-resolution waitable timer | Relying on `Present` to block | An occluded window does not block on `Present`: it drew 3000 fps and used 16 s of CPU on a 10 s flood (5 s paced) |
| Tauri 2 + Svelte 5 | Tauri + React (the spec) | It's Haze's stack: same way of working, less JavaScript, and the window is destroyed on close just like there |
| Rust with `russh` | Go with `x/crypto/ssh` | A single language with Tauri: the broker is a crate the app links, no second process |
| `russh` with `ring` | `aws-lc-rs` (the default) | `aws-lc-rs` needs NASM to build on Windows |
| AES-256-GCM + Argon2id from RustCrypto | libsodium (the spec) | Pure Rust, no C libraries on Windows. Same algorithms the spec asks for |
| Hosts, rules, fingerprints and settings inside the encrypted vault | A plaintext JSON with only the secrets encrypted | The agent runs on the same PC: if the rules were a plain file it could edit them. AES-GCM also detects any change |
| MCP over local HTTP (127.0.0.1) with a token | MCP over stdio with a bridge process | Claude Code speaks HTTP directly, there's no second binary, and stage 3 is the same transport over HTTPS |
| Hand-written MCP protocol (`mcp.rs`, ~200 lines) | Official SDK (`rmcp`) | It's four JSON-RPC methods; the Rust SDK changes its API often and would add weight |
| With the vault locked, the MCP answers "locked" as a tool error | Responding 401 | A 401 makes Claude Code attempt an OAuth login that doesn't exist |
| sudo with `sudo -k -S -p ''` and the password via stdin | `SUDO_ASKPASS`, or the password in the command | It never shows up on the command line or in variables. `-k` forces it to always ask, so it never ends up as input to the command |
| Rules as lines of text (`rm -r\|-R -f`, `path:.ssh`) | Regular expressions or a JSON per rule | They're read and edited in a textarea; the syntax fits in six lines of help |
| What can't be analyzed (program in a variable, pipe to a shell, heredocs) is rejected in free and inspect mode, and flagged in approval | Letting it through | It's the way to hide a forbidden command |
| Inspect mode judges each command by what it does (`intent.rs`: `oc` by verb, `curl` by method and output, `exec` into a pod by the command inside, `redis-cli` by command), and the rest by a base list | A read-only allowlist of program names | The list let `oc get secret` and `oc whoami -t` through and refused `oc exec pod -- ls`, `curl -o /dev/null` or a `/dev/tcp` port test. It's a heuristic (a GET can change a badly made API), so forbidden rules and `path:` still apply first |
| The parser resolves what is fixed in the same line before judging: variables with a literal value assigned for sure before every use (`C=--context=x; oc $C get`), a `for` over fixed words (each value is checked), functions defined before they are called, `case`, `[[ ]]`, `$(( ))` with numbers it can prove. What is only known at run time stays unknown, and arithmetic on it is refused in Inspect (`x='a[$(cmd)]'; echo $((x))` runs `cmd`) | Treating every `$X` as unknown, or trusting any value | 285 of 723 requests that went to a person in a month only looked; most were refused for a variable or shell syntax. Variables that can change (`read`, a branch, a subshell, a pipe, `source`, namerefs) stay unknown, so a hidden command can't slip through |
| Approve a request that only looks and let the rest of that kind through on that host for N minutes | "Allow this pattern for the session" | A pattern only matched the same text again; a time window per host covers the real case (many different queries while investigating) and ends on its own |
| Audit in JSONL with chained HMAC | SQLite | It can be read with any editor, exported by copying the file, and the chain detects deleted or changed lines |
| Auto-lock counts only interface use | Also counting agent requests | Otherwise, an agent could keep the vault open forever |
| Terminal: output through a Tauri `Channel` | Global events | It goes only to the window that requested it and, if the window was closed, the send fails and the session ends on its own |
| Terminal output batched every 8 ms and as raw bytes (`InvokeResponseBody::Raw`) | One base64 message per read | ConPTY delivers one line at a time and each message is an `eval` in the WebView: a 32 MB `type` was 440,000 messages and 4 minutes (release). Batched: 8,000 messages and 66 s, the same as Windows Terminal at the same size. What arrives after a while with no output (a keystroke's echo) goes out immediately |
| Windows Terminal's ConPTY (1.25) instead of Windows' | The system one | It lets Sixel through. With medium outputs (a 90 KB `git log`) it's ~30% slower than the system one (measured in November 2026) |
| Exporting with secrets asks for the master password again | Exporting with the vault open | Someone who sat down at the unlocked PC doesn't walk away with everything |
| Frameless window with a custom bar (tabs in the title bar) | Windows frame and tabs below | It's what Termius does: a single bar at the top. Copied from Haze, including moving and resizing with `SetWindowPos` (with `set_size` the window grew every time it was opened) |
| In a terminal, Ctrl W goes to the shell and the tab closes with Ctrl Shift W; locking is Ctrl Shift L | Ctrl W and Ctrl L always for the app | In bash, Ctrl W deletes the previous word and Ctrl L clears the screen: accidentally closing the session costs more than a modifier |
| Palettes generated by a Python script | Writing them by hand in CSS | 25 palettes are hundreds of variables; in the script each one is a line |
| Updates like Haze: `latest.json` on GitHub Releases, signed, in the background | Notify and have the person download the installer | It's the flow that already works in Haze. Difference: it only installs itself with the window closed, the vault locked and no agent commands, because restarting locks the vault |
| When updating on demand with the vault open, the new version starts unlocked: the old one hands the key to a copy of itself in %TEMP%, which gives it over a named pipe only to the installed `ethereon.exe` (`handoff.rs`) | Asking for the password again; or storing the key in a DPAPI-protected file | Asking for it right after being inside makes no sense. A DPAPI file can be decrypted by any program of the same user (the agent too); the key in the copy's memory, for a few seconds, doesn't open anything the open app didn't already have |
| Optional switch "Ask for the master password when Ethereon starts" (on by default). Off, the vault key is kept in `unlock.key` encrypted with DPAPI for the user (`remember.rs`), and turning it off asks for the master password | Never storing the key; or a flag inside the vault | It is the person's choice to trade security for convenience, and the interface says so: any program of the same user (the agent too) can decrypt the file and open the vault. The file itself is the setting: the agent can only delete it (then it asks again), never create it without the key. Locking by hand or by idle time still asks |
| Custom Select, Switch and Seg | Native `<select>` and checkboxes | On Windows the native `<select>` can't be styled: it broke every theme |
| Clipboard with `tauri-plugin-clipboard-manager` | `navigator.clipboard` | In the WebView, reading the clipboard asks for permissions or fails depending on the origin; the plugin always works |
| Shortcuts and terminal options in the WebView's storage | Inside the vault | They don't affect security, and this way they can be changed with the vault locked |
| Argon2 and AES optimized in `dev` too | Everything unoptimized | Unoptimized, unlocking the vault with `npm run dev` took several seconds |
| Free = total freedom and Guarded = everything except what's forbidden; old vaults with "free" are read as Guarded | Changing the meaning of "free" in place | Otherwise, on update, hosts that were protected by the forbidden list would lose it without warning |
| Dragging hosts with custom mouse events | Browser drag and drop | In Tauri the WebView hands the drag to Windows (for dropping files) and HTML5 events don't arrive |
| Inter + Geist Mono typography in every theme except Athanor | A pixel font for Poolsuite | Each theme's personality goes in colors, borders and shadows; the type stays readable |
| Serial: `Host` gains `transport` and `serial` with `serde(default)`, instead of an enum `Host { Ssh(..), Serial(..) }` | A per-host tagged enum | The enum changed the vault JSON for every host (migration); with the new fields an old vault is read as-is as SSH, and the interface keeps treating all hosts the same (name, group, rules, icon) |
| Serial: one port per host shared between the terminal and the agent (`serial::Conn` with `tap`) | Each one opening the port | A serial port is exclusive: if the terminal has it, the agent couldn't open it. Shared, the person sees live what the agent does, like a shared `screen` |
| Serial: the prompt is recognized on the last line after a `\n`, and it waits 200 ms after seeing it | Cutting at the first `#` or `>` | An output line can end in `#` (`show run` shows comments); the command echo can end in `$`. With the wait, whatever keeps arriving discards the false prompt |
| Serial: in `list_hosts` the agent sees `transport: serial` | Having the host look identical to an SSH one | The agent needs to know there's no shell (no `sh` pipes, no exit code) in order to send the device's commands; the transport isn't a secret, the port is and doesn't leak |
| Serial: `sudo` doesn't exist; Ethereon does `enable` before the command if the prompt ends in `>` | Having the agent send `enable` as a command | The agent never sees the `enable` password, same as sudo's: Ethereon types it when the device asks for it (`serial::ready`) |
| Serial: port errors to the agent without detail (`details in the connection log in Ethereon`) | Passing through the system error | The text of an open error can name the port (`COM3`), which for the agent is like the IP; the detail goes to the connection log that only the person sees |
| Agent files: `download` / `upload` over SFTP, turned on with `Policy::files` (off by default, `serde(default)`) and with its `max_file_kb` limit; inherited from the group like the rest of the rules | `features` on the `Host` (the original plan) or a dedicated per-host switch | It's one more rule about what the agent can do: as part of the policy it's inherited from the group, edited in the same place (switch in the rules editor, for host and group) and an old vault is read as off without a migration |
| Same rules as `run`: host mode, global and host `path:` rules (on the requested path, the one resolved by the server and the `~/` form), approval, rate shared with `run` and audit with size and hash. Read-only: download only; Free: no forbidden list, like in `run` | Separate rules for files | A file is another way to read or write: if `cat ~/.ssh/x` is forbidden, downloading it is too, and there's no second list to maintain |
| Download returns the masked text in the response; it doesn't write to the PC's disk, and binaries are rejected | Downloading to a local file (masked or not) | If it's written to disk, the agent reads it raw and `mask.rs` is bypassed; masking on write doesn't work for a binary, and writing opens the door to overwriting files on the PC. In the response it goes through the same masking as `run` |
| Upload: text in the request or a local file; the local one is resolved (`canonicalize`) and can't be in Ethereon's folder, in credential folders (`~/.ssh`, `~/.aws`, DPAPI, browser profiles...), have a key name (`id_rsa`, `*.pem`, `.env`) or be a network path. Nothing containing a vault secret or a private key goes out, in any mode | Reading any local file, or only the request text | The agent could use Ethereon to read what its own sandbox doesn't let it (confused deputy); a `\\server\...` path would make Windows send the session. The content check stops the case that matters even if the folder list doesn't cover it |
| Upload writes a temp file in the already resolved folder and renames it; it doesn't follow a link at the destination or overwrite without `overwrite`, and it preserves permissions | Opening the destination with `create` | Writing over the file would follow a hard or symbolic link somewhere else (`authorized_keys`); with the rename the directory entry is replaced and nothing more |
| Responses without the resolved path and generic SFTP and connection errors | Passing through the `russh-sftp` or `SshError` error | The resolved path carries the username (`/home/tester`) and connection errors the address; they're not needed for the agent to fix its request |
| Multiple addresses per host (`alt_addrs`, LAN and Tailscale): SSH is opened on all at once and the first one to present the confirmed fingerprint wins | Measuring ping (ICMP) and choosing the lowest latency | Many servers don't answer ICMP, on Windows it needs another API, and ping doesn't tell whether the SSH port works. The race picks the fastest of the working ones, a dead one doesn't cause a wait, and another machine with the same LAN IP on another network loses because its fingerprint doesn't match |
| The fingerprint is confirmed once, on the main address, and applies to all; an address can have its own if a change is confirmed from it | One fingerprint per address | It's the same machine: confirming the same fingerprint twice doesn't protect any more. The per-address one covers the case where a route presents a different key (Tailscale SSH without access to the system keys) |
| Alternative addresses share the host's jumps | Different jumps per address | With Tailscale no bastion is needed from outside; if that case comes up it can be added later without changing the format |
