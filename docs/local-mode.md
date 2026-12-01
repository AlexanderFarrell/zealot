# Local Mode: The Daemon And Its Replica

Sync v2, step 2 (Z-E17-007). The server binary also runs as this machine's
daemon: SQLite in one data folder, listening on `127.0.0.1` only. Every client
on the machine (the desktop app, the CLI, the TUI, MCP, agents) talks to it;
only the daemon talks to a hub. It runs all the time as a per-user service
(below), started at login.

## Data folder

| Platform | Default |
| --- | --- |
| macOS | `~/Library/Application Support/zealot/` |
| Linux | `~/.local/share/zealot/` |

Inside: `zealot.db`, `media/`, `backups/`, and on a replica `replica.json`
(the hub's URL, this device's name, the users with a hub key, "keep all
media"). Pass `--data-dir` to use another folder and `--port` for another port
(default `8457`).

## The service

```bash
zealot-server service install     # install or update, then (re)start
zealot-server service status      # installed? running? pid, port, last exit
zealot-server service start | stop | restart
zealot-server service uninstall   # stop and remove; the data stays
```

`install` writes a systemd user unit on Linux
(`~/.config/systemd/user/zealot.service`) or a LaunchAgent on macOS
(`~/Library/LaunchAgents/com.zealot.server.zealot.plist`). The service starts
at login, restarts after a crash, and runs `zealot-server local` from the
binary that ran `install`, by absolute path. To upgrade, replace that file and
run `service restart`; from a checkout, `npm run server:update` does both (it
builds release `zealot-server`, swaps it in by rename, restarts the service and
waits for the new version). `npm run server:build` only builds. `install` needs a set-up folder (`local init` or
`replica init` first) and writes `service.json` into it (name, port, binary,
manager) for the desktop app and `service status`.

`install` also connects this machine's clients, unless `--no-clients` is given:

- It makes a local token labelled `local` for the folder's person (the
  replica's first user, or the person who owns the notebook; `--username`
  picks another). A re-install replaces it.
- The desktop app's copy goes where it looks: the keychain entry "Zealot local
  token" for the folder (`local-token` with `ZEALOT_TOKEN_STORE=file`).
- The CLI's config (`~/.config/zealot/config.toml`, mode 0600) gets a `local`
  profile for `http://127.0.0.1:<port>`, as the default. A default that
  pointed at a hub is renamed `hub` (or `--hub-profile NAME` when `hub` is
  taken), and its `journal_item` is copied. Other profiles are untouched.
  The CLI, TUI and MCP all use this profile (see `docs/mcp.md`).
- Another service name (such as `zealot-dev`) gets a profile of its own name
  and leaves the default alone.

Every write records the client that made it, from the `X-Zealot-Client`
header: `cli`, `tui`, `desktop`, `mobile`, `web` (the hub's own UI) or `mcp:
<harness>`. History shows it beside the device, on the device and on the hub.
Writes without the header and rule writes record none.

`--name`, `--data-dir` and `--port` run another folder as its own service.
The default is `zealot` on port 8457 in the folder above. Zealot Dev is
`--name zealot-dev`, port 8458, in its `zealot-dev` folder. Any other name
needs a `--port`.

### One daemon per folder

The daemon takes an exclusive OS lock on `daemon.lock` before it touches the
database, and holds it until it exits; the OS frees it on any exit, a crash
included. Then it backs up, migrates, binds its port, and writes
`daemon.json` (pid, port, version, start time). `daemon.json` is for reading;
the lock is the truth.

The port is fixed. A second daemon on the folder, or a taken port, exits with
code **78** and says why (`zealot is already running for <folder> (pid N,
port P)`, or `port P is taken`). The services never restart on 78: systemd has
`RestartPreventExitStatus=78`; launchd can't skip one code, so a daemon run by
launchd exits 0 there instead, and `KeepAlive` restarts only after a failure.
`service status` shows the reason either way.

| While the daemon runs | Commands |
| --- | --- |
| Refused (they rewrite the database): `stop the daemon first: zealot-server service stop` | `local init`, `local join`, `replica init`, `replica repoint`, `replica promote`, `user set-password --data-dir`, `restore` (SQLite) |
| Allowed | `replica status`, `replica token`, `backup create` |
| Allowed, picked up before the next sync | `replica add-key`, `replica keep-all-media` |

The daemon starts even when it can't read its hub keys (the keychain is locked
at login, say). It serves local clients, `/sync/status` reports `hub keys
unavailable`, and it tries the keys again before each sync.

### Logs and version

The daemon writes `logs/server.log` in its folder, rotated at 10 MB keeping 3
files (`RUST_LOG` sets the level; the default is `info`). On macOS, anything
printed before logging starts goes to `logs/service.out.log`; on Linux, to the
journal (`journalctl --user -u zealot`).

`zealot-server --version` and `GET /health/version` give the version with the
git commit, e.g. `0.1.0+61ca3fc6f3`. `GET /health` stays a plain `ok`.

### Other systems

FreeBSD, a different Linux init, and the like: run this as your user, from
your init system's user services or at login:

```bash
/absolute/path/to/zealot-server local --data-dir <folder> --port 8457
```

A service for it should run as the user (the keychain and data folder are
theirs), restart after a crash or an unclean exit but **not** after exit code
78, and keep `ZEALOT_SERVICE=<name>` in the environment so a deliberate stop
is recorded for `service status`. Logs go to `<folder>/logs/server.log`.
Windows support is planned (Z283).

## Standalone

```bash
zealot-server local init --username me   # first run: a local user and their notebook
zealot-server service install            # serve on 127.0.0.1:8457 from now on
zealot-server local                      # or serve in this terminal instead
```

`local init` prints a local token. Without a hub the daemon is the scope's
runner: rules fire here.

## Replica of a hub

```bash
zealot-server replica init --hub https://zealot.example --username alexander --device laptop
zealot-server service install
```

`replica init` needs an empty data folder. It signs in to the hub (the password
from `ZEALOT_HUB_PASSWORD` or a prompt), keeps the device key in the OS
keychain, takes an ID lease, moves this install's system types and kinds out of
the way of the hub's IDs, and installs a snapshot of every scope you belong to:
its users, rows, and the hub sequence to pull from. It prints a local token.

While serving, the daemon renews its lease when it runs low and keeps going
offline with no time limit. It syncs on a schedule (Z-E17-013 R12):

- **Push** once local work has been quiet for 30 seconds, and no later than 2
  minutes after it was first pending. A save folds into its open revision only
  while that is unpushed, so a writing session becomes a few revisions.
- **Pull** with every push; every 5 seconds while anything changed in the last
  2 minutes, either way; every 60 seconds when quiet.
- **Back off** after a failure from 5 seconds, doubling up to 5 minutes. A
  success or a local edit resets it, except after the hub refused the key.

It checks locally what is pending every `ZEALOT_SYNC_SECONDS` (default 2); only
a due push or pull talks to the hub. `GET /sync/status` shows the last sync,
`pending` change sets, `next_sync_at`, `backoff_secs`, `hub_reachable`,
`keys_available`, `auth_failed` (a revoked key, `401`) and the hub `requests`
made since start, by kind. Local work carries on either way.

**Pause Sync** (Z-E17-024) stops every request to the hub (push, pull,
lease, media, and the hub's nudge) for every user on the device, agents
included. Local work carries on and queues as `pending`. It is kept in
`replica.json` (`sync_paused`), survives restarts, and stays on until turned
off; turning it off syncs at once with any backoff cleared. "Sync now" while
paused answers `409 sync is paused`. Turn it on or off by clicking the sync
slot in the desktop status bar, with the Pause Sync switch beside "Sync now"
in Settings → Conflicts (the only place on the phone), with
`POST /sync/pause` and `POST /sync/resume`, or with `replica pause-sync`; a
running daemon picks up the CLI change within a tick. `GET /sync/status`
shows `paused`. On the phone, paused also skips the pull on returning to the
screen and the push on leaving it.

| Command | Does |
| --- | --- |
| `replica token --username U [--device D]` | a new local token for a user of this database |
| `replica add-key --username codex --key K` | keep an agent's hub key, issued on the hub for this device, so its edits push under its own key (Spec R20a) |
| `replica status` | the hub, device, and which users have a key |
| `replica pause-sync on\|off` | Pause Sync: no hub traffic at all until turned off (see below) |
| `replica keep-all-media on\|off` | fetch every media file after each sync, or only on first open (default) |
| `replica promote --username U` | make this replica's data the hub, after the hub is lost |
| `replica repoint --hub URL` | move this replica to a promoted hub |
| `local join --hub URL --username U` | a standalone notebook joins a hub as a new scope |

Add `--key-store file` to `replica init` for throwaway setups where the keychain
would prompt: keys then sit in `hub-keys.json` (mode 0600) beside the database.

## Join a hub (standalone → replica)

A notebook used alone can join a hub later (Spec R19a, S6). Stop the daemon
(`zealot-server service stop`), then:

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

## The phone (iOS)

Z-E17-010. The phone app runs the same replica inside its own process (the
`zealot-local` crate's `EmbeddedReplica`), with no separate daemon. Its screens
call it on `127.0.0.1` at a free port with a local token, the way desktop
clients call the daemon, and only the replica talks to the hub.

- **Data folder:** `Library/Application Support/com.zealot.app/zealot/` in the
  app's container: `zealot.db`, `media/`, `replica.json`, `app-token` (the
  local token), and `logs/app.log` (the place to look on a phone, started
  afresh past 5 MB).
- **Setup:** the first screens ask for the hub URL (the API base, as on the
  web) and then the username, password and this device's name. That's
  `replica init` in-app: the hub key goes in the iOS Keychain and every scope
  is copied.
- **When it syncs:** only while the app runs, because iOS suspends an app
  seconds after it leaves the screen. It pulls on launch and when it comes
  back (serving again on a new port if iOS closed the socket), syncs on the
  daemon's schedule while open, and pushes as it leaves the screen. Offline it
  keeps working on its own data.
- **Not a runner:** rules don't run on the phone; the hub runs them (Spec R18).
- **Not yet:** alarms (Z-E17-010-05, after Z-E17-009), Android (Z-E17-021),
  push (Z-E17-022), media images on the phone.

To try it in the simulator against a throwaway hub, build with
`npx tauri ios build --debug --target aarch64-sim` in `apps/mobile`, install it
with `xcrun simctl install`, then either sign in from the app or, to skip the
screens, set its data folder up from the Mac with
`zealot-server replica --data-dir "<container>/Library/Application Support/com.zealot.app/zealot" init --hub http://127.0.0.1:<port> --username <user> --key-store file`
(`xcrun simctl get_app_container booted com.zealot.app data` gives the
container). The simulator shares the Mac's network, so the replica's port and
the hub's are reachable from both sides.

## What doesn't sync

Derived tables (headings, links, type counts) are rebuilt locally. Sessions,
local tokens and item views stay on the device. A scope this replica doesn't
hold is "not found" to local clients.
