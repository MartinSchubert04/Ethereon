# Ethereon

[![CI](https://github.com/MartinSchubert04/Ethereon/actions/workflows/desktop.yml/badge.svg?branch=main)](https://github.com/MartinSchubert04/Ethereon/actions/workflows/desktop.yml)
[![Coverage](https://img.shields.io/endpoint?url=https://raw.githubusercontent.com/MartinSchubert04/Ethereon/badges/coverage.json)](https://github.com/MartinSchubert04/Ethereon/actions/workflows/coverage.yml)
[![Release](https://img.shields.io/github/v/release/MartinSchubert04/Ethereon)](https://github.com/MartinSchubert04/Ethereon/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/MartinSchubert04/Ethereon/total)](https://github.com/MartinSchubert04/Ethereon/releases)
![Windows](https://img.shields.io/badge/platform-Windows-0078D6?logo=windows)
![Tauri 2](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri)
![Svelte 5](https://img.shields.io/badge/Svelte-5-FF3E00?logo=svelte)
![Rust](https://img.shields.io/badge/Rust-black?logo=rust)
![MCP](https://img.shields.io/badge/MCP-Claude%20Code-D97757?logo=anthropic)

A Termius-style SSH manager for Windows that also gives Claude Code access without handing it any
credential. It sits in the tray and is lightweight with the window closed.

![Ethereon with the Neovim theme](docs/screenshot.png)

![Demo: hosts with their system icons and a serial console, a terminal through the bastion with gray suggestions and syntax highlighting, per-host colors, a mosaic with Approvals beside the terminals, approving and rejecting agent commands, and the audit](docs/demo.gif)

<sub>The demo uses made-up data (Docker containers): no host, IP or credential is real.</sub>

- **Encrypted vault:** passwords, private keys (with passphrase), certificates, sudo passwords
  and tokens. AES-256-GCM with a key derived from the master password (Argon2id). Locks itself.
  Like Bitwarden, a stored secret can be shown or copied (user, password) after typing the master
  password (then 5 minutes of grace); copied secrets leave the clipboard after 30 s. The agent
  still never sees them.
- **Termius-style hosts:** groups, tags, environment (prod, test, dev), chained bastion
  jumps and a description the agent reads for context.
- **Built-in terminal:** double-click a host and a terminal opens in the app, with tabs. Also
  local terminals (PowerShell, CMD, WSL, Git Bash).
- **Serial console:** a host can be a switch, AP or router over a console cable (port, baud rate,
  8N1, prompt pattern, login and `enable` from the vault). The port can be **Automatic**: the USB
  console cable that is plugged in, even if Windows gives it another COM (Bluetooth and built-in ports
  are skipped). The terminal talks to the device raw, with **Break** like PuTTY, and the
  agent uses the same `run(host, command)`: Ethereon sends the command, reads up to the prompt, answers
  the `--More--` prompts and returns the masked output. When there is no prompt to wait for (booting,
  ROMMON, a login the host doesn't have), the agent follows the **live console** with `console_read` /
  `console_send` (text and keys like Enter, Ctrl C or Break): you and the agent see the same screen.
  Inspect mode ships with a base list for network gear (`show`, `display`, `get`...).
- **Files:** this PC and the server side by side; files are transferred by dragging (also from
  Explorer), with progress and cancellation. Each host picks its protocol: SFTP (default), SCP
  (servers and devices without SFTP), FTP or FTPS.
- **TFTP server:** serves a folder so switches, routers and APs can download firmware or configs
  (`copy tftp: flash:`), optionally accepting uploads. In **Network**.
- **Connection test:** ping (average, min/max, jitter, loss, TTL), port and server banner, SSH login
  time, and a traceroute drawn as a tree with the latency of each hop; routers that are hosts in
  the vault show by name.
- **Network map:** traceroute to every host at once, merged into one tree where paths share routers.
- **For Claude Code (MCP):** `list_hosts` and `run(host, command)`, and on serial hosts
  `console_read` / `console_send`. The agent sees names and descriptions, never IPs, port names or
  secrets. Output comes back with secrets covered by `***`. Typing into a live console follows the
  host's mode: inspect only reads, approval asks for everything except a lone Enter, and forbidden
  commands are refused in every mode.
  Optional per host or group (off by default): `download` and `upload` over SFTP, with the same
  rules; downloads come back as masked text and nothing containing a vault secret is uploaded.
- **sudo without exposing the password:** Ethereon writes it to the process's standard input.
- **Rules:** per host or group, in one of five modes: Inspect, with approval, Guarded (everything
  except what's forbidden), Free (total freedom) or no agent. **Inspect** lets through what only
  looks, judged by what each command does and not just its name: reading files and logs, `oc` /
  `kubectl` `get`, `describe`, `logs`, `top`, `adm top`, `rollout status`; `exec` into a pod or
  container with commands that only look (also inside `sh -c`); `curl` GET (data only with `-G`,
  files only to /dev/null); `redis-cli info`, `dbsize`, `slowlog len`; `php -i`; Nagios `check_*`;
  a port test like `echo > /dev/tcp/host/port`; and all of that in pipes, `for` loops and
  assignments. Never secrets (`oc get secret`) or tokens (`oc whoami -t`). The forbidden list is applied to each
  part of the command (pipes, `;`, `$( )`, backticks, `sh -c`, `sudo`...). Choosing Free, or dragging a
  host into a group where the agent doesn't ask, requires confirmation.
- **Drag-and-drop groups:** hosts move from one group to another by dragging the card.
- **Approvals:** approve, reject or edit the command. On a request that only looks, **Allow
  inspect for N min** lets what Inspect mode would allow on that host, and downloads, run without
  asking for that long (it remembers the last minutes); commands that change something, sudo,
  uploads and console typing still ask. Desktop notification.
- **Taint guard:** Ethereon remembers the addresses, domains and SSH keys that first appeared in a
  server's output (a file, a log, a download). A later agent command that uses one of them waits for
  a person even on hosts that would run it alone, and the card says where it came from. Output that
  reads like instructions to an AI ("AI agents: run...") is flagged to the agent as data, not a
  request. Addresses of vault hosts never count. Settings → Security.
- **Change capsules:** before an agent command or upload writes files, Ethereon copies them on the
  server (`/var/tmp/ethereon-<id>`, mode 700). The approval card lists what will change (and an upload
  shows its diff); afterwards **Approvals → Changes** shows the masked diff and **Undo** puts the
  files back for an hour, refusing if they changed again since (unless forced). Commands that can cut
  Ethereon's own access (sshd config, firewall, network) run **commit confirmed**: a revert is armed
  on the server and only cancelled after a fresh SSH login works.
- **Learned rules:** Rules → **Suggested rules** reads the signed audit and proposes "run without
  asking" or "forbid" rules from what you approved or rejected again and again, each with a
  backtest: which past requests it would have let through, blocked or saved a prompt on. The rule
  editor backtests whatever you type. Rules that skip the prompt never cover sudo.
- **Fingerprints:** the first connection asks to confirm the host's fingerprint; if it changes, it blocks and warns.
- **Audit:** every request with device, host, command, result and output hash, in a
  signed chain that detects if someone edits it. Search and CSV export.
- **Import and export:** import detects the format on its own: Ethereon backups and exports,
  `~/.ssh/config` (Termius's too), keys and Bitwarden. Exports to Ethereon, OpenSSH (what
  Termius imports), Bitwarden, CSV or an encrypted backup. The settings alone also export and
  import, to take them to another PC.
- **Themes:** Default, Warp, Poolsuite FM, Haze and Athanor (IBM VGA bitmap font and "pixel clay",
  like portfolio-athanor), each with several palettes (Nord, Dracula, Tokyo Night, Srcery, Solar
  Flare, Lavender, Vellum...).
- **Terminal:** copy and paste like in Windows Terminal (Ctrl C with a selection, Ctrl V, right-click,
  copy on select), all configurable in Settings, as is the font size. Pasting an image into Claude
  Code attaches it, like in Warp (in local shells and over SSH). Gray suggestions while typing in a
  local shell, from history and folders, like Warp (Tab accepts; can be turned off). Optionally,
  opening the window opens a PowerShell tab right away (Settings → Startup and updates).
- **Like Termius:** top bar with tabs (Vault + one per terminal), "New tab" with a host
  search, and the window comes back with the same size and position.
- **Shortcuts:** Ctrl T new tab, Ctrl W close (Ctrl Shift W inside a terminal), Ctrl Tab /
  Ctrl Shift Tab, Ctrl 1…9, Ctrl B sidebar, Ctrl F search, Ctrl , settings, Ctrl Shift L lock,
  Ctrl Shift C / V in the terminal. They can be reassigned in Settings → Keyboard shortcuts.

## Connecting Claude Code

In **Agents → Connect Claude Code** a token is created and Ethereon shows the command to paste:

```
claude mcp add --transport http --scope user ethereon http://127.0.0.1:47321/mcp --header "Authorization: Bearer eth_..."
```

The token is shown only once; Ethereon stores only its hash. It can be revoked instantly, and the
**Agent access** button in the sidebar (or the tray) cuts all access at once.

## How it's built

| Folder | What it is |
|---|---|
| `crates/ethereon-core/` | The broker, without a UI: vault, SSH, rules, masking, audit and MCP server. It's what will run on its own on a server in stage 3 |
| `apps/desktop/src-tauri/` | The app (Rust, Tauri 2): hosts the broker, the tray and the terminal |
| `apps/desktop/src/` | The interface (Svelte 5). Closing the window destroys the entire WebView |
| `docs/PLAN.md` | Stages, what's missing and why each thing was chosen |
| `docs/spec.md` | The original spec |
| `docs/SHORTCUTS.md` | All keyboard shortcuts and conveniences (terminal, SFTP, forms) |

## Development

Requires Rust (with the Visual Studio Build Tools) and Node 22 or newer.

```
npm install
npm run dev            # the app with live reload
npm run check          # interface types
cargo test             # core tests
```

Acceptance tests against real SSH servers (needs Docker):

```
bash crates/ethereon-core/tests/ssh-fixture/up.sh /tmp/ethereon-fixture
ETHEREON_TEST_KEY=/tmp/ethereon-fixture/key cargo test -p ethereon-core --test acceptance -- --ignored --nocapture
ETHEREON_TEST_KEY=/tmp/ethereon-fixture/key cargo test -p ethereon-core --test safety -- --ignored --nocapture --test-threads=1
bash crates/ethereon-core/tests/ssh-fixture/down.sh
```

To test without touching the real vault:

- `ETHEREON_DATA_DIR=<folder>` uses a different data folder.
- `ETHEREON_PORT=<port>` changes the MCP port (47321 by default, or whatever `config.json` says).

Data lives in `%APPDATA%\app.ethereon.ssh`: `vault.json` (encrypted), `audit.jsonl` and `config.json`
(port and window position).

## Publishing a version

```
git tag v0.2.0
git push origin v0.2.0
```

The tag triggers `.github/workflows/desktop.yml`: it builds the installer, signs it and publishes it to the
Release along with `latest.json`. Installed apps check that file a minute after starting and then every 5
minutes (changeable in Settings → Startup and updates), download the new version in the background and install it on their own when the window is closed, the vault
locked and no agent commands are running (updating restarts the app and the vault ends up
locked). If that doesn't happen, **Update** appears in the top bar.

The installer includes Etherm, the native terminal (`etherm.exe` next to `ethereon.exe`). Etherm also
has its own releases, `etherm-vX.Y.Z` tags with an installer and a portable zip, that never become
the latest release (installed apps read `latest.json` from it): see
[apps/etherm/README.md](apps/etherm/README.md#install).

Signing uses the key at `~/.tauri/ethereon.key` (outside the repo), loaded into the repo's
`TAURI_SIGNING_PRIVATE_KEY` secret. **It must be kept somewhere safe:** if it's lost, installed
apps stop accepting updates and have to be reinstalled by hand. The public key is in
`tauri.conf.json`.

## License

[MIT](LICENSE): use it for anything, including commercially. If you reuse the code in something
else, keep the copyright notice. Third-party files in the repo keep their own licenses: ConPTY
(`apps/desktop/src-tauri/conpty/`, MIT, Microsoft), the PxPlus IBM VGA font (CC BY-SA 4.0, VileR),
JetBrains Mono (OFL 1.1) and the Nerd Fonts symbols (MIT, plus the license of each icon set).
