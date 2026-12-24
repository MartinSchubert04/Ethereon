# CLAUDE.md

Ethereon: a Termius-style SSH manager with a vault that gives Claude Code access over MCP without ever
handing it a credential. Tauri 2 + Svelte 5, with the broker in a separate Rust crate.

## Where each decision lives

| Question | File |
|---|---|
| What the user asked for | `docs/spec.md` |
| Stages, what's missing, discarded alternatives | `docs/PLAN.md` |
| How the interface should look | `DESIGN.md` |
| What each broker module does | header comment of each file in `crates/ethereon-core/src/` |
| How to debug the interface (debug mode, test copy) | `docs/DEBUG.md` |
| Covers with friends online (`[online]`, `"people": true`) and their server | `docs/etherm-online.md`, `services/online/README.md` |
| How to make an Etherm design (cover, animations, shaders over the terminal) without a release | `docs/etherm-designs.md` |

## Commands

```powershell
npm run dev     # the app with live reload
npm run check   # svelte-check
npm test -w @ethereon/app   # tests of apps/ethereon/src/lib
cargo test      # core and app tests
cargo test -p etherm   # Etherm's (not in the root `cargo test`)
cargo test -p etherm-online   # the service behind the online covers
npm run bump 3.23.0          # new Ethereon version, everywhere it lives
npm run bump etherm 0.23.0   # new Etherm version
```

Before calling a change done, with no errors or warnings:

- Rust in `crates/` or `src-tauri/`: `cargo test`.
- `apps/etherm/`: `cargo test -p etherm`.
- The interface: `npm run check` and `npm test -w @ethereon/app`.
- `ssh`, `broker`, `policy`, `mcp`, `transfer` or `remote`: also the acceptance tests (see README).

A security hole that is still open never goes to GitHub as a test: the repo is public. It lives in
`crates/ethereon-core/tests/local_security.rs` (ignored by git, runs with `cargo test` on this PC). Once
fixed, its test moves to `tests/security.rs`, in the commit that fixes it, and from there runs in CI.

## Versions: commit, tag and push

Every finished fix or feature (tests and check green) gets published without waiting to be asked:
bump the version, commit, tag, and push `main` and the tag. Several fixes done in one go (a review, a
batch) go out in one release, not one each: every release is an update the installed apps download.

- **One commit per fix or improvement**, each with its test and working on its own, so any of them can
  be undone with `git revert`. The release commit (`vX.Y.Z`) comes last and only bumps the version.
- **Which number goes up** (semver, `MAJOR.MINOR.PATCH`):
  - `x.y.Z` (patch): fixes and small tweaks to something that already existed (a text, a width,
    a bug).
  - `x.Y.0` (minor): something new that can be used (an option, an icon, a screen), without
    breaking anything.
  - `X.0.0` (major): breaks something that already exists (the vault format without a migration, the
    MCP API, removing a feature). Ask before bumping it.
- **Bumping**: `npm run bump X.Y.Z` writes it in the seven places where it lives (listed in
  `scripts/bump.mjs`) and changes nothing if one doesn't match. Not by hand.
- **Etherm has its own version** (`npm run bump etherm X.Y.Z`, tag `etherm-vX.Y.Z`), and Ethereon
  carries it in its installer: a change in `apps/etherm` needs both releases, Etherm's commit and tag
  first. Etherm's never becomes GitHub's "latest": the installed apps look for their update there.
- **Commit**: `vX.Y.Z: <summary>` and in the body one line per change, in Spanish, ending
  with the version (see `git log`). Tag `vX.Y.Z` on that commit.
- **After pushing**, wait for the runs to finish: the release exists only if CI passes, and `latest` must
  be the new `vX.Y.Z`.
- Changes that are neither a fix nor a feature (docs, this file) are committed and pushed without a tag.

## Structure

```
crates/ethereon-core/src/   broker without a UI
  vault.rs                encrypted file (AES-256-GCM + Argon2id)
  model.rs                what's inside the vault
  shell.rs, policy.rs     command parser and rules
  intent.rs               Inspect mode: whether a command only looks, by what it does (oc, curl, exec...)
  opts.rs, sed.rs         which options take a value (wrappers, docker, systemctl...); what a sed script does
  mask.rs                 output masking
  audit.rs                log with chained HMAC
  ssh.rs                  connections, jumps, fingerprints, exec, PTY
  serial.rs               serial console (console cable): shared port, prompt-based exec,
                          pagers, login, live console (history with a cursor, keys, Break),
                          Automatic port (the USB adapter); `Link` trait to test it without hardware
  broker.rs               ties everything together and dispatches by transport (SSH or serial); the only thing the UI and the MCP use
  mcp.rs                  MCP server (HTTP, hand-written JSON-RPC)
  import.rs, export.rs    ssh config, keys, Bitwarden; OpenSSH, Bitwarden, CSV, JSON
  files.rs                SFTP and local disk for the person (no rules)
  transfer.rs             agent files over SFTP (`download` / `upload`): paths, content, local files
  links.rs                folder copies that meet links: a loop ends, a broken one doesn't stop the rest
crates/ethereon-core/tests/ acceptance tests and the test SSH containers
apps/ethereon/src-tauri/  tray, window, UI commands (commands.rs), terminal (SSH, serial and local), files.rs (SFTP),
                          owner.rs (which window owns each session), logfile.rs (`ethereon.log`),
                          hotkey.rs (global hotkey), conpty/ (Windows Terminal's ConPTY, see its README)
apps/ethereon/src/        UI: views/ (one per section), components/, lib/, styles/
apps/etherm/               Etherm: native terminal (Win32 + ConPTY + Direct3D 11), see its README; build with
                          `cargo build -p etherm` (not in the root `cargo test`)
```

## Project rules

- **The agent never reaches a secret.** Nothing returned by `mcp.rs` or `Broker::agent_*` may
  include IPs, serial port names (`COM3`), usernames, credentials or unmasked output. Whatever
  unlocks, edits or exports exists only as a Tauri command.
- **The broker doesn't know how a command travels.** Rules, approvals, masking and auditing
  are the same for SSH and serial; only `Broker::exec` dispatches on `Host::transport`.
- **Everything that affects security goes inside the vault** (rules, fingerprints, devices, settings),
  never in a plain file: the agent runs on the same PC and could edit it.
- **Tauri commands are thin.** The logic goes in `ethereon-core`, so stage 3 can replace them
  with HTTP without rewriting anything.
- **Themes only through variables.** Colors live in `src/styles/themes.css`; components have no
  hardcoded colors. A new theme = one block there + one line in `src/lib/themes.ts`.
- Docs in English; code comments in Spanish; interface text in English, literal (see `DESIGN.md`).
- **Rust disk space.** In November 2026 `target/` reached ~110 GB (plus ~12 GB in the
  worktrees) and filled C:. So it doesn't happen again:
  - `--release` only to publish or to test the installer.
  - In a worktree (`.claude/worktrees/`) build with `CARGO_TARGET_DIR` pointing to the `target/`
    of the main repo (`$env:CARGO_TARGET_DIR="<repo>\target"`), don't create a new one. When the
    task is done, `git worktree remove` the worktree.
  - Before the push that publishes a task that compiled, look at the size of `target/`: over 40 GB,
    `cargo clean`. Under that, leave it: a full batch of work takes about 18 GB, and starting from 0
    costs minutes of compiling every time. First, close the test instance running from there (Windows won't let you delete its .exe).
