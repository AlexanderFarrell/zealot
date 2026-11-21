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
| `replica promote --username U` | make this replica's data the hub, after the hub is lost |
| `replica repoint --hub URL` | move this replica to a promoted hub |
| `local join --hub URL --username U` | a standalone notebook joins a hub as a new scope |

Add `--key-store file` to `replica init` for throwaway setups where the keychain
would prompt: keys then sit in `hub-keys.json` (mode 0600) beside the database.

## Join a hub (standalone → replica)

A notebook used alone can join a hub later (Spec R19a, S6). Stop the daemon,
then:

```bash
zealot-server local join --hub https://zealot.example --username friend --device laptop
```

Each local scope uploads as a **new scope** you own on the hub. Its IDs are the
device's own, so the hub gives every row a new one and rewrites what points at
rows: `item_id` and other link fields, Parent and other item attributes,
`#<id>` in item bodies, and the `under`, `linked_from` and item-valued filters
of saved views. Rule code is not rewritten: rules whose code names an old ID
are listed in Conflicts to check.

Other local users (agents, a second person) become new hub users with their own
names; `--map codex=codex` maps one to an existing hub user instead. A name
already taken on the hub stops the join until it is mapped. Agents need a key
issued on the hub for this device (`replica add-key`) before their edits push.

The data folder then becomes an ordinary replica: the old database is kept as
`zealot.db.pre-join`, history is copied over renumbered and attributed to the
hub users, media files are sent to the hub, and a new local token is printed.
If the rebuild fails after the hub took the notebook, the old database is
untouched; set the device up with `replica init` into an empty folder.

## Promote a replica (the hub is lost)

Never automatic (Spec R19, S4). On the new server, with a copy of a replica's
data folder (ideally one with `keep-all-media on`):

```bash
zealot-server replica --data-dir ./copy promote --username alexander   # sets your password
DATABASE=sqlite DB_FILENAME=./copy/zealot.db MEDIA_PATH=./copy/media zealot-server
zealot-server user --data-dir ./copy set-password --username wife      # prints a one-time password
```

Promotion jumps the ID counter and each scope's sequence 10,000,000 past what
the copy holds, so nothing the dead hub handed out is reused. What the copy had
written and never pushed becomes the hub's record. Replica copies hold no
passwords, so people sign in again.

On every other device, stop the daemon, then:

```bash
zealot-server replica repoint --hub https://new.zealot.example
```

It signs in to the new hub, claims the ID ranges the dead hub gave this device
(so what it made offline pushes with the same IDs), takes a new lease, and
re-sends rows it had pulled from the dead hub past the point the promoted copy
had reached, as this device's user. Then it syncs. Agents' keys are dropped and
need `replica add-key` again. Whatever reached only the dead hub and no
surviving device is lost; that is what backups are for.

## What doesn't sync

Derived tables (headings, links, type counts) are rebuilt locally. Sessions,
local tokens and item views stay on the device. A scope this replica doesn't
hold is "not found" to local clients.
