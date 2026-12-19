# Changelog

All notable changes to Ethereon are listed here, newest first. Versions follow
[semver](https://semver.org/): `MAJOR.MINOR.PATCH`.

## 3.20.0

### Added

- **Taint guard.** Ethereon remembers, per device, the addresses, domains and SSH keys that first
  appeared in a server's output. A later command that uses one of them waits for a person in every
  mode except Free, and the approval card says where the indicator came from. Output that reads like
  instructions to an AI is flagged to the agent. Only an approval clears an indicator. It can be
  turned off in Settings → Security.
- **Change capsules.** Before an agent command or upload runs, the approval card lists what it will
  change. The files are copied on the server (`/var/tmp/ethereon-<tag>`, mode 700), and
  Approvals → Changes shows the masked diff with Undo for one hour. Undo refuses when the file
  changed again since, and "Undo anyway" forces it. Copies older than 24 hours are swept by the next
  snapshot.
- **Commit confirmed.** A command that can cut Ethereon's own access (sshd, firewall, network
  config) arms a revert on the server. It is cancelled only after a fresh SSH login works; if the
  login fails, the server puts the change back by itself.
- **Learned rules.** Rules suggests run-without-asking and forbid rules from repeated approvals and
  rejections in the signed audit. Each suggestion shows a backtest: prompts saved, refusals made
  automatic, extra prompts, and refused commands that would have run. The rule editor shows the same
  backtest for rules written by hand. Rules that skip the prompt never cover `sudo`.
- MIT license.

### Fixed

- The taint memory is kept when the vault locks or agent access is turned off. Before, an agent
  that had read planted text could run the matching command unprompted after an unlock.
- The change card no longer lists a destination path that `cp` only might create.
- The diff view shows the `---` and `+++` header lines as headers, not as removed and added lines.
- The Approvals subtitle now says what the screen holds.

### Not covered

- Capsules for network gear over serial or TFTP are not built (SSH only).
- The firewall revert of commit confirmed was tested with an sshd lockout, not with a real firewall:
  the test container has no `NET_ADMIN`.
- The taint memory lives in RAM, so restarting Ethereon forgets it.
