# Online covers

A cover can show friends: whoever has Etherm open and is connected to the same small server, on a Tailscale
network. Etherm only knows who is online. What a person looks like and where they are (around a campfire, in a
boat) is up to the cover, which is a [design](etherm-designs.md) like any other with `"people": true` in its overlay
([People](etherm-designs.md#people)). Everyone connected sees everyone, whatever cover each one uses.

It is off until you turn it on, and Etherm brings no address of any server. Without a connection those covers
work too, with you alone.

The first one is
[campfire](https://github.com/MartinSchubert04/dotfiles/tree/main/etherm/designs/campfire): a camp at night made
of letters. Like the rest of the designs it does not come inside Etherm: copy its folder to
`~/.config/etherm/designs/` and choose it in Settings → Cover.

## With friends

You need, once:

1. Tailscale installed and connected, and the invitation to the server accepted (a link your friend sends you).
2. In Etherm, Settings → Online:
   - **Server**: the full name your friend gave you (`machine.tailnet-name.ts.net`).
   - **Group code**: only if they gave you one.
   - **Nickname** and **Look** (1 to 6: each cover draws its own six figures).
   - **Connect with friends**: on.
3. A cover with people, in Settings → Cover.

The first line of the Online page says how it is going: `Connected. 3 online.`, or what is missing. **Hide** takes
out of your picture the nicknames you write there; nobody is told.

The same in `etherm.toml`:

```toml
[online]
on = true
address = "machine.tailnet-name.ts.net"
name = "Moss"
look = 4
```

To set up the server (a home machine with Docker is enough) and let friends reach it, see
[services/online/README.md](../services/online/README.md).

## What the others can know

| They see | They never get |
|---|---|
| Your nickname and look | Commands, their output or how they ended |
| Here, busy or away | Folders, tab titles, files |
| When you arrive and leave | Hosts, IP addresses, your Windows user or PC name |

- **Busy** means a command is running in some window; **away**, that nobody touched the PC for ten minutes. A
  state is told only after it has lasted a minute, and at most every three minutes, so nobody can tell when a
  command started. Your own figure changes at once, only on your screen.
- The friend who runs the server also has what Tailscale shows of the machines that connect, as with any
  service on a tailnet.
- The group code is written as plain text in `etherm.toml`. It keeps uninvited people of the tailnet out; it is
  not a password. Do not reuse one.

## How it works

`etherm --online` is one process per PC, without a window. The first Etherm window that needs it opens it, and it
closes 20 seconds after the last window, or as soon as the option is turned off. It holds the only connection, a
WebSocket to `address` on port 7740, and a local pipe to the windows. It opens no shell, has no access to
Ethereon's vault, and the windows tell it one thing: whether a command is running.

- It connects only to addresses of the Tailscale network (`100.64.0.0/10`, `fd7a:115c:a1e0::/48`) or of this PC.
  Tailscale encrypts the way, so the WebSocket has no TLS of its own.
- Without an answer the cover goes on with you alone, with no notices. It tries again after 4 seconds, 8, 16... up
  to every 10 minutes. After a wrong code, every 10 minutes or as soon as you change the settings.
- Whatever arrives is checked before it is drawn: nicknames of up to 16 plain letters, known looks and states, 24
  people. Nothing from the network is ever written to the terminal grid.

The format of the messages and their limits are in `services/online/src/lib.rs`.

A cover with people stops when the window is minimized or covered, when it scrolls away, in battery saver and over
remote desktop (there it stays as a still picture that changes when the terminal does).

## Trying it without anybody

```powershell
etherm --check-design campfire --people 10 --mouse 625,395 --size 164x46 --at 1,4 --out C:\some\folder
cargo run -p etherm-online                                        # the service, on this PC
cargo run -p etherm-online --example crowd -- 127.0.0.1:7740 5    # five made-up friends
```

With `address = "127.0.0.1"`, Etherm connects to them.
