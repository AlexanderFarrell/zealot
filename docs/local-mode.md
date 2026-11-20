# Local Mode: The Daemon And Its Replica

Sync v2, step 2 (Z-E17-007). The server binary also runs as this machine's
daemon: SQLite in one data folder, listening on `127.0.0.1` only. Every client
on the machine (the desktop app, the CLI, the TUI, MCP, agents) talks to it;
only the daemon talks to a hub. The desktop app starts and stops it itself
(Settings → Local server); this page is the same thing by hand.

## Data folder

| Platform | Default |
| --- | --- |
| macOS | `~/Library/Application Support/zealot/` |
| Linux | `~/.local/share/zealot/` |

Inside: `zealot.db`, `media/`, `backups/`, and on a replica `replica.json`
(the hub's URL, this device's name, the users with a hub key, "keep all
media"). Pass `--data-dir` to use another folder and `--port` for another port
(default `8457`).

## Standalone

```bash
zealot-server local                      # serve on 127.0.0.1:8457
zealot-server local init --username me   # first run: a local user and their notebook
```

`local init` prints a local token. Without a hub the daemon is the scope's
runner: rules fire here.

## Replica of a hub

```bash
zealot-server replica init --hub https://zealot.example --username alexander --device laptop
zealot-server local
```

`replica init` needs an empty data folder. It signs in to the hub (the password
from `ZEALOT_HUB_PASSWORD` or a prompt), keeps the device key in the OS
keychain, takes an ID lease, moves this install's system types and kinds out of
the way of the hub's IDs, and installs a snapshot of every scope you belong to:
its users, rows, and the hub sequence to pull from. It prints a local token.

While serving, the daemon renews its lease when it runs low, pushes and pulls
every `ZEALOT_SYNC_SECONDS` (default 5), and keeps going offline with no time
limit. `GET /sync/status` shows the last sync; a revoked key shows as a `401`
there and local work carries on.

| Command | Does |
| --- | --- |
| `replica token --username U [--device D]` | a new local token for a user of this database |
| `replica add-key --username codex --key K` | keep an agent's hub key, issued on the hub for this device, so its edits push under its own key (Spec R20a) |
| `replica status` | the hub, device, and which users have a key |
| `replica keep-all-media on\|off` | fetch every media file after each sync, or only on first open (default) |

Add `--key-store file` to `replica init` for throwaway setups where the keychain
would prompt: keys then sit in `hub-keys.json` (mode 0600) beside the database.

## What doesn't sync

Derived tables (headings, links, type counts) are rebuilt locally. Sessions,
local tokens and item views stay on the device. A scope this replica doesn't
hold is "not found" to local clients.
