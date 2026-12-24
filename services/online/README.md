# Online

The small service behind Etherm's online covers: it keeps who is connected, for one group of
friends. It has no database, writes nothing to disk and logs only how many people there are. It is meant for
a home server reached over Tailscale, never for the public internet.

What it knows of each person: nickname, look, one of three states (`present`, `busy`, `away`) and the group
code. It knows nothing about covers, and a message with any other field is refused. How the whole feature works,
and what the people who connect have to do, is in [docs/etherm-online.md](../../docs/etherm-online.md).

## Deploy

On a Linux machine with Docker (Compose v2) and Tailscale:

```bash
git clone <this repository> && cd ethereon
echo 'ONLINE_CODE=some words you choose' > services/online/.env   # optional
./services/online/deploy.sh
```

Run the script again for every update. It builds the image, publishes the container on `127.0.0.1:7740` only,
waits until it is healthy and runs `tailscale serve --bg --tcp=7740 tcp://127.0.0.1:7740`, so only your tailnet
reaches it. The last line it prints is the address to write in Etherm.

To take it down: `tailscale serve --tcp=7740 off` and `docker compose down` in this folder.

## Letting friends in

1. Tailscale admin console → Machines → your server → **Share**, and send the link to your friend. Leave
   "Allow use as an exit node" off.
2. Access controls: give guests this port of this machine and nothing else.

   ```jsonc
   "grants": [
     // your own devices, as always
     { "src": ["autogroup:member"], "dst": ["*"], "ip": ["*"] },
     // the friends of the group: only this service
     { "src": ["friend@example.com"], "dst": ["100.x.y.z"], "ip": ["tcp:7740"] }
   ]
   ```

   Replace `100.x.y.z` with the server's Tailscale address. No rule may have `"src": ["*"]`: that includes the
   guests, and they would reach everything the rule allows.
3. Your friend writes the full name of the server (`machine.tailnet-name.ts.net`) in Etherm. Short names do
   not work on a shared machine.

## Limits

24 people, 64 connections, messages of up to 512 bytes, 12 messages every 20 seconds per person. A change of
state shows at most once every two minutes. A person who loses the connection keeps the place for 20 seconds.
Web pages are refused (any request with an `Origin` header), so a site open in a browser on the tailnet cannot
connect.

| Variable | Default | |
|---|---|---|
| `ONLINE_BIND` | `127.0.0.1:7740` (`0.0.0.0:7740` inside the container) | Where it listens. |
| `ONLINE_CODE` | empty | The group code. Empty: whoever reaches the port gets in. |

## Tests

```
cargo test -p etherm-online
```

They start the real service on a free local port: a full house of 24, cut connections, wrong codes and
messages made to break it.
