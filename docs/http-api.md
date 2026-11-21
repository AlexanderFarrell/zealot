# Zealot HTTP API Reference

This document covers every HTTP endpoint exposed by the Zealot backend. It is intended for script authors, client developers, and anyone who wants to interact with Zealot programmatically without reading the server source.

---

## Overview

| Property | Value |
|---|---|
| Default base URL | `http://localhost:8456` |
| Content-Type (requests) | `application/json` |
| Content-Type (responses) | `application/json` (except exports and file downloads) |

All endpoints under `/item`, `/item_type`, `/attribute`, `/comment`, `/planner`, `/repeat`, `/rule`, `/media`, and `/account` require authentication. The health endpoints and `POST /auth/api_key` are public.

---

## Why use the API?

The HTTP API exposes the full Zealot data model over a standard REST interface. Every operation available in the web UI is also available programmatically — which opens up a range of workflows the UI alone cannot support.

- **Script your workflow.** Any shell script, Python script, or HTTP client can create items, set attributes, and read the planner. A cron job that fetches today's scheduled items and prints them to your terminal takes about ten lines of shell.
- **Integrate with other tools.** Pull data in from external sources (GitHub issues become Zealot tasks; calendar events appear on the planner) or push Zealot data out (export completed tasks to a spreadsheet, trigger a notification when a goal's status changes).
- **Build your own clients.** The official web and mobile apps communicate with Zealot exclusively through this API. You can build a thin CLI, a status-bar widget, a mobile shortcut, or a custom dashboard using the same interface.
- **Automate beyond the rules engine.** The built-in rules engine runs Lua on the server. The HTTP API lets you drive the same logic from any language, any machine, and any trigger — a push notification, a webhook, a scheduled GitHub Action.

A minimal example — fetch today's plan from a shell script:

```bash
curl -s -H "x-api-key: zlt_abc123" \
  "http://localhost:8456/planner/day/$(date +%Y-%m-%d)" | jq '.[].title'
```

---

## Authentication

Zealot supports two authentication methods. **API keys are preferred for scripts** because they bypass session cookie and CSRF requirements.

### API key (recommended for scripts)

Pass the raw key in an HTTP header:

```
x-api-key: zlt_abc123...
```

No cookies or CSRF tokens are needed. Every endpoint that accepts a session also accepts an API key.

### Session (browser / interactive use)

Session-based auth uses two cookies set by the server on login:

| Cookie | HTTP-only | Purpose |
|---|---|---|
| `session_id` | yes | Authenticates the session |
| `csfr_` | no | CSRF token (readable by JS) |

Mutating requests (`POST`, `PUT`, `PATCH`, `DELETE`) made with a session must also include:

```
x-csrf-token: <value of the csfr_ cookie>
```

If the tokens do not match the server returns `403 Forbidden`.

### Getting an API key

**Option 1 — single request (no prior session needed):**

```
POST /auth/api_key
```

```json
{
  "username": "alice",
  "password": "hunter2",
  "label": "My script"
}
```

Response:

```json
{
  "key": "zlt_abc123...",
  "api_key_id": 7,
  "label": "My script",
  "created_at": "2026-06-05 10:00:00"
}
```

Save the `key` immediately — it is shown only once.

**Option 2 — via the account API (requires an active session):**

```
POST /account/api-keys
{"label": "My script"}
```

Returns the same `CreateApiKeyResponseDto` shape above.

---

## Error shapes

All errors return a plain-text body (not JSON).

| Status | Body | When |
|---|---|---|
| 400 | error message string | Invalid input (validation failure, bad filter op, etc.) |
| 401 | `Unauthorized` | Not authenticated, or resource belongs to another account |
| 403 | `Forbidden` | CSRF token missing or mismatched |
| 404 | `Not found` | Resource does not exist |
| 409 | error message string | Resource is in use and cannot be deleted (pass `?force=true` to override), or a content write's `expected_version` is stale |
| 500 | `Internal error` | Unexpected server error |

---

## Common types

### ItemDto

Returned by all item endpoints.

```json
{
  "item_id": 42,
  "title": "My item",
  "content": "Body text in ZealotScript",
  "attributes": {
    "Status": "In Progress",
    "Due Date": "2026-06-30"
  },
  "types": [
    { "type_id": 3, "is_system": false, "name": "Task" }
  ],
  "links": [
    { "other_item_id": 10, "relationship": "parent" }
  ],
  "version": "3f1a9c0b2d4e5f60",
  "archived": false,
  "created_at": 1782777600,
  "updated_at": 1782864000
}
```

`created_at` and `updated_at` are when the item was created and last changed, in Unix seconds (UTC). They are read-only: item requests do not take them. Servers that predate them omit the fields, and clients read a missing value as 0.

`version` is a short SHA-256 hash of `content`. It changes exactly when the body changes. Send it back as `expected_version` on a content write to have the write refused (409) if someone else changed the body since you read it.

### Attribute wire formats

Attributes are stored as typed values. The JSON representation on the wire:

| Base type | JSON type | Example |
|---|---|---|
| `text` | string | `"hello"` |
| `integer` | number (i64) | `42` |
| `decimal` | number (f64) | `3.14` |
| `date` | string | `"2026-06-05"` |
| `week` | string | `"2026-W23"` |
| `dropdown` | string (must be a configured value) | `"High"` |
| `boolean` | boolean | `true` |
| `item` | number (item_id i64) | `99` |
| `email` | string | `"me@example.com"` |
| `telephone` | string | `"+1 555 123 4567"` |
| `url` | string (http or https URL) | `"https://example.com"` |
| `media` | string (http(s) URL or `/api/media/...` path) | `"/api/media/a/b.png"` |
| `place` | string (address, or `"lat,lon"`) | `"51.5, -0.12"` |
| `list` | array of any scalar above | `[1, 2, 3]` |

Dates use `YYYY-MM-DD`. Weeks use `YYYY-Www` with a zero-padded two-digit week number (e.g. `2026-W03`).

### Item relationships

The `relationship` field in a link is a lowercase string. Well-known values:

| Value | Meaning |
|---|---|
| `parent` | Hierarchical parent (creates the item tree) |
| `blocks` | This item blocks the other |
| `tag` | Tag relationship |
| `topic` | Topic grouping |
| `other` | Generic / unclassified |

Any custom lowercase string is also valid.

---

## Endpoints

### Health

| Method | Path | Auth | Description |
|---|---|---|---|
| GET | `/health/` | No | Returns `"ok"` |
| GET | `/health/ready` | No | Returns `"ready"` |

---

### Auth — `/auth`

| Method | Path | Auth | Description |
|---|---|---|---|
| GET | `/auth/` | No | Check session; refreshes CSRF cookie |
| GET | `/auth/is_logged_in` | No | Same as above |
| POST | `/auth/register` | No | Create account and log in |
| POST | `/auth/login` | No | Log in |
| POST | `/auth/logout` | Session | Log out and clear cookies |
| POST | `/auth/api_key` | No | Get API key in one request using credentials |

All successful auth responses set `session_id` (HTTP-only, 30 days) and `csfr_` (not HTTP-only, 30 days) cookies and return `AccountDto`.

**POST /auth/register**

```json
{
  "username": "alice",
  "password": "hunter2",
  "email": "alice@example.com",
  "given_name": "Alice",
  "surname": "Smith"
}
```

**POST /auth/login**

```json
{
  "username": "alice",
  "password": "hunter2"
}
```

**AccountDto** (returned on login, register, and session check):

```json
{
  "account_id": 1,
  "username": "alice",
  "email": "alice@example.com",
  "given_name": "Alice",
  "surname": "Smith",
  "settings": {},
  "has_api_key": true
}
```

---

### Account — `/account`

All endpoints require authentication.

| Method | Path | Description |
|---|---|---|
| PATCH | `/account/settings` | Update account settings |
| GET | `/account/api-keys` | List your API keys |
| POST | `/account/api-keys` | Create an API key for yourself |
| DELETE | `/account/api-keys/{id}` | Revoke an API key |
| GET | `/account/devices` | The Devices list |
| POST | `/account/devices` | Issue a key for a user on a named device |
| DELETE | `/account/devices/{id}` | Revoke a key |
| GET | `/account/agents` | Agent users in scopes you own |
| POST | `/account/agents` | Add an agent user |

A key is one user on one device. The `label` is the device name, unique per user. A key made
at sign-in or with `POST /account/api-keys` takes the next free name when the name is taken
("Desktop 2"), so it never signs out another device.

**PATCH /account/settings** — body is a free-form JSON object stored as account settings.

**POST /account/api-keys**

```json
{ "label": "My script" }
```

Returns `CreateApiKeyResponseDto` (see [Getting an API key](#getting-an-api-key)).

**GET /account/api-keys** — returns an array of `ApiKeyRecordDto` (raw key is not included):

```json
[
  { "api_key_id": 7, "label": "My script", "created_at": "2026-06-05 10:00:00" }
]
```

**DELETE /account/api-keys/{id}** and **DELETE /account/devices/{id}** revoke one of your keys,
or a key of a user in a scope you own. They return `204 No Content`, or `404` when there is no
such key you can revoke. A revoked key is refused at once (`401`).

**GET /account/devices** lists your keys and those of every user in a scope you own (agents,
other people), owner first. `last_used_at` is when the key last authenticated a request, at most
a minute stale:

```json
[
  { "api_key_id": 41, "account_id": 5, "username": "codex", "user_kind": "agent",
    "device": "laptop", "label": "laptop", "created_at": "2026-11-19 11:02:00",
    "last_used_at": "2026-11-19 11:05:12" }
]
```

**POST /account/devices** issues a key and returns `CreateApiKeyResponseDto`. `user_id` is
yours when absent; an owner may issue keys for agents in their scopes (`403` otherwise). The key
that user had on that device is revoked.

```json
{ "user_id": 5, "device": "laptop" }
```

**POST /account/agents** adds an agent user (no password, keys only) as an editor of your home
scope and returns `201` with `{ "account_id", "username", "created_at" }`. Names are 1 to 30
characters and unique. An agent's edits are recorded as the agent, so history shows it and
rollback by user can undo it. Each scope also has a rules user: rules write as it, and their
revisions carry the rule's ID.

---

### Sync — `/sync`

Sync v2 between a replica and its hub. Every synced row takes its ID from one counter on the hub, so an ID means the same row on every copy. A replica takes its IDs from leases.

| Method | Path | Description |
|---|---|---|
| `POST` | `/sync/lease` | Issue a lease of 10,000 IDs to the calling key's device |
| `GET` | `/sync/counter` | This server's role and where its next ID comes from |
| `POST` | `/sync/push` | Hub: take a replica's change sets, pushed under their author's key |
| `GET` | `/sync/pull?scope=&after=&limit=` | Hub: accepted revisions of a scope after a sequence number |
| `GET` | `/sync/scopes` | Hub: the scopes the caller belongs to |
| `GET` | `/sync/snapshot?scope=` | Hub: everything in one scope, for a new replica |
| `POST` | `/sync/run` | Replica: push pending changes to the hub, then pull |
| `GET` | `/sync/status` | Replica: its hub and how the last sync went |
| `GET` | `/sync/conflicts?limit=` | Lost and rejected edits in the caller's scopes, newest first |
| `GET` | `/sync/media/{id}` | Hub: a media file's bytes, by manifest row |
| `PUT` | `/sync/media/{id}` | Hub: a replica's bytes for a manifest row, checked against its hash |
| `GET` | `/sync/media-missing` | Hub: manifest rows in the caller's scopes whose bytes it lacks |

**POST /sync/lease** needs an API key, because a lease goes to that key's device; a browser session gets `400`. A replica answers `409`: only the hub issues leases. Concurrent requests never get overlapping blocks. IDs run from `start_id` up to, not including, `end_id`.

```json
{ "lease_id": 3, "start_id": 40001, "end_id": 50001, "device": "laptop" }
```

**GET /sync/counter** returns `{ "role": "hub" | "replica", "next_id", "end_id", "remaining" }`. On the hub, `end_id` and `remaining` are `null` because its counter has no end. On a replica, `remaining` counts the IDs left in the active lease and in queued leases.

**POST /sync/push** (hub, API key). Body `{ "change_sets": [{ "change_set_id", "account_id", "device", "edited_at", "revisions": [...] }] }`, where each revision is a stored revision on the wire (system types and kinds named, see `docs/migrations.md`). A change set whose `account_id` isn't the key's user is `refused` and not stored; the replica keeps it pending. Otherwise the hub checks the user's role in every scope the change set touches, that existing rows stay in their scope, and that new rows take IDs from a lease issued to the key's device. A failure **rejects the whole change set**: it is kept on the hub as rejected revisions (shown in Conflicts) and never applied. An accepted change set is settled field by field, comparing the revision's `before` with what the hub holds now:

- unchanged since the edit was made → the value lands (`accepted`);
- an item body changed on both sides → three-way line merge from `before`; two appends both survive, the one the hub had first coming first (`merged`);
- otherwise → the edit made later wins, by its `edited_at` clamped to the hub's clock (ties go to the one arriving later). A pushed value that loses is stored as a `lost` revision; a hub value that loses has its revision marked `lost`. Multi-value fields (Parent, lists, types) count as one whole value.

Accepted fields are applied as one change set by the author on the pushing device, at the edit's time, so event rules see when the edit was made. The answer lists, per change set, its `outcome` (`accepted`, `rejected`, `refused`), a `reason`, and per field its `outcome`, `hub_seq`, and the hub's `value` afterwards. The same push sent twice applies once.

**GET /sync/pull** (hub, member of the scope) returns `{ "scope_id", "revisions", "seq", "members" }`: accepted revisions numbered after `after`, in hub order, at most `limit` (default and maximum 500), the scope's current sequence, and its users (`account_id`, `username`, `email`, `given_name`, `surname`, `kind`, `role`; never passwords or keys). The replica keeps its users and roles the hub's.

**GET /sync/scopes** (hub) returns `{ "scopes": [{ "scope_id", "name", "role" }] }`.

**GET /sync/snapshot** (hub, member of the scope) returns `{ "scope", "seq", "members", "rows" }`: every row of the scope, deleted ones included, as `{ "table", "row_id", "fields", "times" }`, where `fields` are the synced fields as revisions carry them (system types and kinds named) and `times` an item's created and updated times in Unix seconds. `seq` is read first; an edit landing meanwhile is in the rows and is pulled again, which changes nothing. A new replica installs it with `zealot-server replica init`.

**Moments on the wire** (comment `time`, statistic `occurred_at`, date attributes) are Unix seconds on both engines.

**POST /sync/run** (replica) asks for a new lease when under half a lease of IDs is left, pushes pending change sets in order, each user's under their own key, then pulls every scope it holds until caught up. The hub and keys are the ones `zealot-server replica init` set up (`replica.json` beside the database, keys in the OS keychain); the daemon also runs this every few seconds by itself. Pulled revisions are applied in hub order and stored in the replica's history under the hub's numbers. **A field with a pending local edit keeps the local value**; that edit goes up next and the hub settles it. Where the hub holds something else after a push (merged, lost, rejected), the replica takes the hub's value; a rejected new row is deleted. Returns `{ "pushed", "accepted", "merged", "lost", "rejected", "held", "held_users", "pulled", "kept_local" }`. `held` counts change sets left pending because their user has no key here or the hub refused the key. On a hub it answers `409`; with no hub set up, `409` too.

**GET /sync/status** returns `{ "role", "configured", "hub_url", "last_run", "last_ok", "last_error", "last_report", "ids_left" }` (times in milliseconds). A revoked key shows as `last_error` `"hub: refused: 401 ..."`; local work carries on.

**Media** (Design §5). `media_file` is a synced manifest: one row per file with its `path` (relative to the scope owner's media folder), `size`, SHA-256 `hash` and `deleted`. Uploads, renames and deletes through `/media` record it; the hub also scans its media folder at start for files the manifest doesn't list. A replica pulls the manifest like any row. Bytes come from `GET /sync/media/{id}` on first open, or after each sync with "keep all media" on (`zealot-server replica keep-all-media on`, off by default), and are refused if they don't match the hash. Bytes made on a replica go up with `PUT /sync/media/{id}` after the row is pushed (editors and owners only; wrong bytes get `400`). A rename or delete that arrives by sync moves or removes the file; a changed hash removes the stale bytes until they are fetched again. Files of users who own no scope (agents) stay outside the manifest.

**GET /sync/conflicts** returns `{ "entries": [{ "revision_id", "state": "lost" | "rejected", "table", "row_id", "item_id", "item_title", "field", "before", "after", "current", "user", "device", "edited_at" }] }`. `after` is the value that didn't land and `current` what the field holds now.

---

### Items — `/item`

All endpoints require authentication.

| Method | Path | Description |
|---|---|---|
| GET | `/item/` | Get root items (no parent link) |
| GET | `/item/?type=Task` | Get items of a given type |
| POST | `/item/` | Create item |
| GET | `/item/recent` | Get recently modified items |
| GET | `/item/title/{title}` | Get item by exact title |
| GET | `/item/id/{item_id}` | Get item by ID |
| GET | `/item/id/{item_id}/export/pdf` | Export item as PDF |
| GET | `/item/id/{item_id}/export/docx` | Export item as DOCX |
| GET | `/item/search?term=foo` | Search items by title keyword |
| GET | `/item/children/{item_id}` | Get items with a parent link to this item |
| GET | `/item/related/{item_id}` | Get items linked to this item (any relationship) |
| POST | `/item/filter` | Filter items by attribute values |
| POST | `/item/grep` | Find matching lines in item content |
| POST | `/item/rebuild-links` | Rebuild wiki-link relationships from item bodies |
| PATCH | `/item/{item_id}` | Update item |
| POST | `/item/{item_id}/content` | Apply one targeted content edit |
| DELETE | `/item/{item_id}` | Delete item |
| PATCH | `/item/{item_id}/attr` | Set (merge) attributes on an item |
| PATCH | `/item/{item_id}/attr/rename` | Rename an attribute key |
| DELETE | `/item/{item_id}/attr/{key}` | Remove an attribute |
| POST | `/item/{item_id}/assign_type/{type_name}` | Assign a type to an item |
| DELETE | `/item/{item_id}/assign_type/{type_name}` | Unassign a type from an item |

#### Pagination

`GET /item/recent` supports:

| Param | Default | Description |
|---|---|---|
| `limit` | 30 | Maximum number of items to return |
| `offset` | 0 | Number of items to skip |

All other listing endpoints return all matching items with no pagination.

#### POST /item/ — create item

```json
{
  "title": "Write homepage copy",
  "content": "Draft content here.\n\nCan use [[wiki links]].",
  "attributes": {
    "Status": "Not Started",
    "Due Date": "2026-06-30"
  },
  "types": ["Task"],
  "links": [
    { "other_item_id": 10, "relationship": "parent" }
  ]
}
```

`attributes`, `types`, and `links` are optional. Returns `ItemDto`.

#### PATCH /item/{item_id} — update item

All fields are optional. `item_id` in the body must match the path parameter.

```json
{
  "item_id": 42,
  "title": "Updated title",
  "content": "Updated body",
  "attributes": { "Status": "In Progress" },
  "links": [{ "other_item_id": 10, "relationship": "parent" }],
  "expected_version": "3f1a9c0b2d4e5f60"
}
```

Returns updated `ItemDto`. With `expected_version`, the update is refused with 409 if the content no longer has that version, and the content write is a compare-and-swap against the body that was checked.

#### POST /item/{item_id}/content — targeted content edit

Applies one edit to the current body on the server and writes it with a compare-and-swap, so a concurrent write is never overwritten. `op` is one of:

```json
{ "op": "replace", "old": "exact old text", "new": "new text", "replace_all": false, "expected_version": "3f1a9c0b2d4e5f60" }
{ "op": "append", "text": "- a new log line" }
{ "op": "replace_section", "heading": "## Detail", "content": "New section body" }
```

- `replace` matches `old` literally (never a regex). It must match exactly once unless `replace_all` is true.
- `append` adds `text` as a new paragraph at the end.
- `replace_section` replaces everything after the heading line up to the next heading of the same or higher level (nested headings included); the heading line is kept. `heading` is the text (`Detail`) or text with level (`## Detail`). Headings inside fenced code blocks are ignored.
- `expected_version` is optional on every op.

Returns:

```json
{ "item_id": 42, "title": "My item", "version": "9b2e...", "content_chars": 5120, "changed_lines": { "start": 12, "removed": 1, "added": 1 } }
```

`changed_lines` is absent when the edit left the body unchanged. Errors: 400 when `old` is empty, not found, or ambiguous, or the heading is missing or ambiguous (the message names the matching lines); 404 when the item does not exist; 409 when `expected_version` is stale or another write landed first.

#### POST /item/grep — line-level content search

```json
{ "pattern": "Z190", "regex": false, "under": 11, "types": ["Ticket"], "context_lines": 1, "limit": 20, "offset": 0 }
```

Only `pattern` is required. Matching is case-insensitive; `pattern` is literal unless `regex` is true. `under` limits the search to descendants of that item (through `Parent` links, excluding the item itself) and `types` to items with any of those types. `context_lines` is capped at 10, `limit` defaults to 20 (max 100). Returns one row per matching item, in item id order:

```json
{
  "count": 1,
  "next_offset": 20,
  "items": [
    { "item_id": 12, "title": "Ticket A", "match_count": 1, "lines": ["2-before", "3:fixes Z190.", "4-after"] }
  ]
}
```

`lines` follow `grep -n`: `N:` for a matching line, `N-` for context, and `--` between separate groups. At most 50 matching lines are listed per item; `truncated: true` marks an item with more (`match_count` still counts them all). `next_offset` is present while more matching items remain.

#### PATCH /item/{item_id}/attr — merge attributes

Merges the provided key-value pairs into the item's existing attributes. Omitted keys are left unchanged.

```json
{ "Status": "Complete", "Priority": "High" }
```

Returns `200 OK`.

#### PATCH /item/{item_id}/attr/rename

```json
{ "old_key": "Status", "new_key": "state" }
```

Returns `200 OK`.

#### DELETE /item/{item_id}/attr/{key}

Returns `200 OK`.

#### POST /item/filter — filter by attribute

```json
{
  "filters": [
    { "key": "Status", "op": "eq", "value": "In Progress", "list_mode": "any" },
    { "key": "Priority", "op": "eq", "value": "High", "list_mode": "any" }
  ],
  "limit": 50,
  "offset": 0
}
```

Filter operators: `eq` / `=`, `ne` / `!=` / `<>`, `gt` / `>`, `lt` / `<`, `gte` / `>=`, `lte` / `<=`, `ilike`, `exists`, `missing`. `exists` and `missing` test whether the item has the attribute at all; `value` may be omitted.

The keys `created` and `updated` filter on the item's timestamps, compared as UTC days (`YYYY-MM-DD`). Values may use relative dates, resolved in the account time zone (setting `timezone`, then `ZEALOT_TIMEZONE`, then UTC) when the request runs: `$today`, `$today-Nd`, `$today+Nd`, `$this_week`, `$this_week±Nw`, `$this_month`, `$this_year`. Other strings starting with `$` are literals; a known token with a bad offset is a 400.

`value` may be a scalar or an array of candidate values. `list_mode` applies when the attribute is a list type: `any` (default; any candidate may match), `all` (every candidate must match), `none` (no candidate may match). For scalar attributes use `any`.

`ilike` performs a case-insensitive substring match for text values. `limit` defaults to 50 and is capped at 100. `offset` defaults to 0.

Returns array of `ItemDto`.

#### POST /item/query — query by type, subtree, links, and attributes

The query behind MCP `filter_items`. Every part is optional, but at least one of `types`, `under`, `filters`, `any_of`, or `linked_from` is required. All parts are ANDed.

```json
{
  "types": ["Ticket"],
  "type_mode": "any",
  "under": 11,
  "filters": [{ "key": "Status", "op": "eq", "value": "Working" }],
  "any_of": [
    [{ "key": "Date", "op": "eq", "value": "$today" }],
    [{ "key": "Week", "op": "eq", "value": "$this_week" }]
  ],
  "linked_from": 4753,
  "sort": { "key": "Priority", "direction": "desc" },
  "include_archived": false,
  "limit": 50,
  "offset": 0
}
```

- `under` keeps descendants of that item through `Parent` links, excluding the item itself.
- `filters` use the operators, system keys and relative dates described under `POST /item/filter`.
- `any_of` is a list of filter groups. Each group's filters are ANDed and the groups are ORed.
- `linked_from` keeps only items that item links to with `[[wikilinks]]`.
- `sort.key` is `title`, `created`, `updated`, or a scalar attribute. Items without the attribute sort last.
- `limit` defaults to 50 and is capped at 100.

Returns `{ "items": [ItemDto], "total": n }`, where `total` counts all matches.

#### Saved Views — `/view`

A Saved View is an item typed `Saved View` whose content holds one fenced `zealot-view` block
with `{"query": <the /item/query body>, "group_by"?: "<key>", "columns"?: ["<key>"], "display"?: "cards" | "table"}`.
A column key is an attribute key, or `created` / `updated` for the item's read-only timestamp (`created_at` / `updated_at` on each `ItemDto`), which a table shows as a date.
`display` is how the web UI shows the result by default; it is a viewer preference and never changes the query.

- `POST /view/{item_id}/run` with optional body `{ "limit"?: n, "offset"?: m }` returns
  `{ view_id, title, total, offset, items: [ItemDto], group_by?, groups?: [{ key, label, item_ids }], columns?, warnings? }`.
  `limit` defaults to the definition's limit, then 50, and is capped at 100. Groups cover the returned page. `display` is echoed when the definition sets it.
- `POST /view/run` with `{ "definition": {...}, "limit"?: n, "offset"?: m }` runs an unsaved definition (the builder preview). The result is the same shape with no `view_id`.
- `GET /view/{item_id}/inspect` returns `{ view_id, title, definition, resolved_query, today, time_zone, total, elapsed_ms, warnings? }`.
- `POST /view/validate` with `{ "definition": {...} }` returns the same report for an unsaved definition.

`400` means the item isn't a Saved View, its block is missing, duplicated, unclosed or invalid, or its query is rejected. The message names which.

#### POST /item/rebuild-links

Scans all item bodies for `[[wiki link]]` syntax and updates the link records in the database. Returns:

```json
{ "rebuilt": 47 }
```

#### Exports

`GET /item/id/{item_id}/export/pdf` and `.../export/docx` return the item rendered as a file download. The `Content-Disposition` header includes the sanitised item title as the filename.

---

### Item Types — `/item_type`

All endpoints require authentication.

| Method | Path | Description |
|---|---|---|
| GET | `/item_type/` | List all types |
| GET | `/item_type/summary` | List types with item counts |
| GET | `/item_type/{type_id}` | Get type by ID |
| GET | `/item_type/name/{name}` | Get type by name |
| POST | `/item_type/` | Create type |
| PATCH | `/item_type/{type_id}` | Update type |
| DELETE | `/item_type/{type_id}` | Delete type |
| POST | `/item_type/{type_id}/attr_kind` | Associate attribute kinds with a type (adds requirements; accepts `?dry_run=true`) |
| GET | `/item_type/{type_id}/non_compliant` | Items missing required attributes (`?limit=&offset=`) |
| DELETE | `/item_type/{type_id}/attr_kind` | Disassociate attribute kinds |

#### ItemTypeDto

```json
{
  "type_id": 3,
  "is_system": false,
  "name": "Task",
  "description": "A unit of work",
  "required_attributes": ["Status", "Due Date"]
}
```

#### ItemTypeSummaryDto

```json
{
  "type_id": 3,
  "is_system": false,
  "name": "Task",
  "required_attributes_count": 2,
  "item_count": 14
}
```

#### POST /item_type/ — create type

```json
{
  "name": "Task",
  "description": "A unit of work",
  "required_attributes": ["Status"]
}
```

#### PATCH /item_type/{type_id} — update type

All fields optional. `type_id` in the body must match the path parameter.

```json
{
  "type_id": 3,
  "name": "Task",
  "description": "Updated description",
  "required_attributes": ["Status", "Due Date"],
  "required_defaults": { "Status": "To Do", "Due Date": null },
  "dry_run": false
}
```

`required_defaults` sets (a value) or clears (`null`) a type-level default for a required attribute, overriding the attribute kind's default for items of this type; keys not listed are unchanged. Each key must be required by the type after this update, and the value is validated by the kind's rules (400 otherwise; relationship kinds and system types take none). The type response lists them as `required_defaults`. `POST /item_type/` accepts the same field. When a new requirement backfills existing items, each item gets the effective default over all its types: type-level defaults that agree, else the kind default.

Adding keys to `required_attributes` checks the type's existing items first (see "Changing a type's requirements" in `data-model.md`). Keys whose attribute kind has a default are backfilled on every item lacking a value; this happens in one transaction and fires no per-item events. If any added key has no default and some items lack it, nothing changes and the response is `409 Conflict`:

```
Cannot require 'Due Date' on type 'Task': 12 existing item(s) lack a value and there is no default to fill it. Nothing was changed. ...
```

With `"dry_run": true` nothing is written and no 409 is returned. The response is the type plus a `report` (also present, without `dry_run`, whenever `required_attributes` is sent):

```json
{
  "type_id": 3, "name": "Task", "required_attributes": ["Status"],
  "report": {
    "dry_run": true,
    "added": ["Due Date"], "removed": [],
    "backfilled": { "Priority": 4 },
    "non_compliant": { "total": 12, "by_key": { "Due Date": 12 }, "sample_ids": { "Due Date": [3, 8, 9] } }
  }
}
```

`backfilled` counts items given a default; `non_compliant` counts items lacking an added key that has no default (up to 50 sample ids per key). Removing keys is never validated.

#### GET /item_type/{type_id}/non_compliant — items out of compliance

Items of the type that lack some currently required attributes, for repairing data left invalid by older versions. `limit` (default 50, max 200) and `offset` page the list; archived items are included.

```json
{ "total": 2, "items": [ { "item_id": 7, "title": "Draft", "archived": false, "missing": ["Due Date"] } ] }
```

Such items can still be edited toward compliance: an edit is accepted when it introduces no newly missing required attribute.

#### DELETE /item_type/{type_id} — delete type

Returns `200 OK` with no body on success.

If any items are currently assigned this type, returns `409 Conflict` with a message such as:
```
Item type 'Task' is assigned to 37 item(s). Unassign first or pass force=true.
```

Pass `?force=true` to proceed anyway; the cascade constraint removes all type assignments from items (items themselves are not deleted).

System types (`is_system: true`) cannot be deleted and return `400`.

#### POST /item_type/{type_id}/attr_kind — associate attribute kinds

Body is a JSON array of attribute kind keys:

```json
["Status", "Due Date", "Priority"]
```

Adds these as required attributes with the same existing-item check, backfill, and `409` as `PATCH`. Pass `?dry_run=true` to preview. The response is the `report` object shown above.

#### DELETE /item_type/{type_id}/attr_kind

Same shape — array of keys to disassociate.

---

### Attributes — `/attribute`

Attributes here are **attribute kinds** — the schema definitions shared across all items. Individual item attribute values are set via `/item/{id}/attr`.

All endpoints require authentication.

| Method | Path | Description |
|---|---|---|
| GET | `/attribute/` | List all attribute kinds |
| POST | `/attribute/` | Create attribute kind |
| GET | `/attribute/id/{kind_id}` | Get by ID |
| PATCH | `/attribute/id/{kind_id}` | Update by ID |
| GET | `/attribute/key/{key}` | Get by key |
| DELETE | `/attribute/key/{key}` | Delete by key |

#### AttributeKindDto

```json
{
  "kind_id": 5,
  "key": "Status",
  "description": "Current work status",
  "is_system": false,
  "base_type": "dropdown",
  "config": { "values": ["Not Started", "In Progress", "Complete", "Blocked"] }
}
```

#### POST /attribute/ — create attribute kind

The `base_type` string and `config` shape depend on the type:

| base_type | config shape |
|---|---|
| `text` | `{ "min_len": 0, "max_len": 500, "pattern": null }` (all optional) |
| `integer` | `{ "min": null, "max": null }` (optional bounds) |
| `decimal` | `{ "min": null, "max": null }` (optional bounds) |
| `date` | `{}` |
| `week` | `{}` |
| `boolean` | `{}` |
| `item` | `{}` |
| `email`, `telephone`, `url`, `media`, `place` | `{}` |
| `dropdown` | `{ "values": ["Option A", "Option B"] }` |
| `list` | `{ "list_type": "text" }` (or any other scalar type name); `{ "list_type": "dropdown", "values": [...] }` is a multi-select |

```json
{
  "key": "Status",
  "description": "Current work status",
  "base_type": "dropdown",
  "config": { "values": ["Not Started", "In Progress", "Complete", "Blocked"] }
}
```

#### DELETE /attribute/key/{key} — delete attribute kind

Returns `200 OK` with no body on success.

If any items have a value stored for this attribute key, returns `409 Conflict` with a message such as:
```
Attribute kind 'Status' is used by 14 item(s). Delete those values first or pass force=true.
```

Pass `?force=true` to proceed anyway; all per-item attribute values for this key are deleted before the kind is removed.

#### PATCH /attribute/id/{kind_id} — update attribute kind

All fields optional. `kind_id` in the body must match the path parameter.

```json
{
  "kind_id": 5,
  "key": "Status",
  "description": "Updated description",
  "base_type": "dropdown",
  "config": { "values": ["Not Started", "In Progress", "Complete", "Blocked", "Cancelled"] }
}
```

---

### Comments — `/comment`

All endpoints require authentication.

| Method | Path | Description |
|---|---|---|
| GET | `/comment/item/{item_id}` | Get all comments for an item |
| GET | `/comment/day/{date}` | Get comments for a day (`YYYY-MM-DD`) |
| POST | `/comment/` | Add comment |
| PATCH | `/comment/{comment_id}` | Update comment |
| DELETE | `/comment/{comment_id}` | Delete comment |

#### CommentDto

```json
{
  "comment_id": 11,
  "item": { /* ItemDto */ },
  "timestamp": "2026-06-05 09:30:00",
  "content": "This is a comment."
}
```

#### POST /comment/ — add comment

```json
{
  "item_id": 42,
  "timestamp": "2026-06-05 09:30:00",
  "content": "Leaving a note here."
}
```

Timestamp format: `YYYY-MM-DD HH:MM:SS`.

#### PATCH /comment/{comment_id} — update comment

All fields optional. `comment_id` in the body must match the path parameter.

```json
{
  "comment_id": 11,
  "content": "Corrected text.",
  "timestamp": "2026-06-05 09:35:00"
}
```

---

### Planner — `/planner`

Returns items that have an attribute value placing them on the requested time range. All endpoints require authentication and return an array of `ItemDto`.

| Method | Path | Example |
|---|---|---|
| GET | `/planner/day/{date}` | `/planner/day/2026-06-05` |
| GET | `/planner/week/{week}` | `/planner/week/2026-W23` |
| GET | `/planner/month/{month}/year/{year}` | `/planner/month/6/year/2026` |
| GET | `/planner/year/{year}` | `/planner/year/2026` |

Date format: `YYYY-MM-DD`. Week format: `YYYY-Www`. Month is an integer `1`–`12`.

Items appear on the planner when they have a `date` or `week` attribute matching the requested range.

---

### Repeats — `/repeat`

Repeats track completion status for recurring items. All endpoints require authentication.

| Method | Path | Description |
|---|---|---|
| GET | `/repeat/items` | List all items enrolled in the repeat tracker |
| GET | `/repeat/day/{date}` | Get repeat entries for a day (`YYYY-MM-DD`) |
| GET | `/repeat/range` | Get repeat entries across a date range (`?start=YYYY-MM-DD&end=YYYY-MM-DD`) |
| PUT | `/repeat/status` | Update the status of a repeat entry |

#### RepeatEntryDto

```json
{
  "status": "Complete",
  "item": { /* ItemDto */ },
  "date": "2026-06-05",
  "comment": "Done early."
}
```

Status values: `Complete`, `Skip`, `Alternate`, `Not Complete`.

#### GET /repeat/items

Returns `ItemDto[]` — all items that have the `Repeat` type assigned. Useful for building a habits overview or settings screen without needing to guess a date.

#### GET /repeat/range

Query parameters:

| Parameter | Required | Description |
|---|---|---|
| `start` | yes | Start date (`YYYY-MM-DD`, inclusive) |
| `end` | yes | End date (`YYYY-MM-DD`, inclusive) |

Returns `RepeatEntryDto[]` — one entry per item per day in the range on which that item is scheduled. Items that have no `repeat_entry` record for a day default to `Not Complete`. Returns `400` if either date is malformed or if `end` is before `start`.

#### PUT /repeat/status

```json
{
  "item_id": 42,
  "date": "2026-06-05",
  "status": "Complete",
  "comment": "Done early."
}
```

`status` and `comment` are optional. Returns `204 No Content`.

---

### Rules — `/rule`

Rules are Lua scripts that run automatically in response to events or on a schedule. All endpoints require authentication.

| Method | Path | Status | Description |
|---|---|---|---|
| GET | `/rule/` | 200 | List all rules |
| POST | `/rule/` | 201 | Create rule |
| GET | `/rule/{id}` | 200 | Get rule by ID |
| PATCH | `/rule/{id}` | 200 | Update rule |
| DELETE | `/rule/{id}` | 204 | Delete rule |
| POST | `/rule/{id}/run` | 200 | Run rule manually now |

#### RuleDto

```json
{
  "rule_id": 1,
  "account_id": 1,
  "name": "Stamp complete date",
  "description": "Sets a CompletedAt date when Status becomes Complete",
  "trigger": { "kind": "on_attribute_set", "attribute_key": "Status" },
  "script": "-- Lua script here",
  "enabled": true,
  "created_at": "2026-06-01T08:00:00",
  "last_run_at": "2026-06-05T09:00:00",
  "last_error": null,
  "last_output": "stamped item 42"
}
```

#### TriggerKind

The `trigger` object is a tagged union on the `kind` field:

| kind | Extra fields | Description |
|---|---|---|
| `on_item_create` | — | Fires when any item is created |
| `on_item_update` | — | Fires when any item is updated |
| `on_item_delete` | — | Fires when any item is deleted |
| `on_comment_add` | — | Fires when a comment is added |
| `on_type_assign` | `type_name?: string` | Fires when a type is assigned (optionally filtered to one type) |
| `on_type_unassign` | `type_name?: string` | Fires when a type is unassigned |
| `on_attribute_set` | `attribute_key?: string` | Fires when an attribute is set (optionally filtered to one key) |
| `cron` | `expression: string` | Cron schedule expression |
| `interval` | `seconds: number` | Repeats every N seconds |
| `manual` | — | Only runs when triggered explicitly via `POST /rule/{id}/run` |

Examples:

```json
{ "kind": "cron", "expression": "0 9 * * 1-5" }
{ "kind": "interval", "seconds": 3600 }
{ "kind": "on_type_assign", "type_name": "Task" }
{ "kind": "on_attribute_set", "attribute_key": "Status" }
{ "kind": "manual" }
```

#### POST /rule/ — create rule

```json
{
  "name": "Daily summary",
  "description": "Generates a daily plan item at 8am",
  "trigger": { "kind": "cron", "expression": "0 8 * * *" },
  "script": "-- Lua code",
  "enabled": true
}
```

`description` and `enabled` (defaults to `true`) are optional.

#### PATCH /rule/{id} — update rule

All fields optional.

```json
{
  "enabled": false,
  "script": "-- Updated Lua"
}
```

#### POST /rule/{id}/run — run now

No request body. Returns `RuleRunResult`:

```json
{
  "rule_id": 1,
  "success": true,
  "output": "processed 3 items",
  "error": null,
  "duration_ms": 42
}
```

---

### Media — `/media`

File and folder management. All endpoints require authentication.

| Method | Path | Description |
|---|---|---|
| GET | `/media/` | List root directory |
| GET | `/media/*path` | List directory or download file |
| POST | `/media/mkdir` | Create folder |
| POST | `/media/*path` | Upload file (multipart/form-data) |
| PATCH | `/media/rename` | Rename file or folder |
| DELETE | `/media/*path` | Delete file or folder |

#### GET /media/ and GET /media/*path

If the path is a folder, returns a directory listing:

```json
{
  "files": [
    {
      "path": "images/photo.jpg",
      "size": 204800,
      "is_folder": false,
      "modified_at": 1717580400
    },
    {
      "path": "images/archive",
      "size": 0,
      "is_folder": true,
      "modified_at": 1717500000
    }
  ]
}
```

`size` is in bytes. `modified_at` is a Unix timestamp.

If the path is a file, returns the file as a download with:
- `Content-Type` guessed from the file extension
- `Content-Disposition: attachment; filename="..."`
- `ETag: <sha256 of file contents>`

**Conditional GET:** pass `If-None-Match: <etag>` to get `304 Not Modified` if the file has not changed.

#### POST /media/mkdir

```json
{ "folder": "documents/2026" }
```

Returns `200 OK`.

#### POST /media/*path — upload

Send `multipart/form-data` with the file field. The path determines where the file is stored.

```
curl -X POST http://localhost:8456/media/images/photo.jpg \
  -H "x-api-key: $KEY" \
  -F "file=@photo.jpg"
```

#### PATCH /media/rename

```json
{
  "old_location": "images/old-name.jpg",
  "new_name": "new-name.jpg"
}
```

`new_name` is just the filename, not a full path. Returns `200 OK`.

#### DELETE /media/*path

Returns `200 OK`.

---

## curl examples

Set your API key once:

```bash
export BASE=http://localhost:8456
export KEY=zlt_your_key_here
```

### Get an API key

```bash
curl -s -X POST "$BASE/auth/api_key" \
  -H "Content-Type: application/json" \
  -d '{"username":"alice","password":"hunter2","label":"My script"}' \
  | jq .key
```

### Create an item

```bash
curl -s -X POST "$BASE/item/" \
  -H "Content-Type: application/json" \
  -H "x-api-key: $KEY" \
  -d '{
    "title": "Write homepage copy",
    "content": "Draft content here.",
    "types": ["Task"],
    "attributes": {"Status": "Not Started", "Due Date": "2026-06-30"}
  }' | jq .item_id
```

### Get item children

```bash
curl -s "$BASE/item/children/10" \
  -H "x-api-key: $KEY" | jq '.[].title'
```

### Filter items by attribute

```bash
curl -s -X POST "$BASE/item/filter" \
  -H "Content-Type: application/json" \
  -H "x-api-key: $KEY" \
  -d '{
    "filters": [
      {"key": "Status", "op": "eq", "value": "In Progress", "list_mode": "any"}
    ],
    "limit": 50,
    "offset": 0
  }' | jq '.[].title'
```

### Search items by title

```bash
curl -s "$BASE/item/search?term=homepage" \
  -H "x-api-key: $KEY" | jq '.[].title'
```

### Add a comment

```bash
curl -s -X POST "$BASE/comment/" \
  -H "Content-Type: application/json" \
  -H "x-api-key: $KEY" \
  -d '{
    "item_id": 42,
    "timestamp": "2026-06-05 09:30:00",
    "content": "Reviewed and approved."
  }' | jq .comment_id
```

### Create a rule

```bash
curl -s -X POST "$BASE/rule/" \
  -H "Content-Type: application/json" \
  -H "x-api-key: $KEY" \
  -d '{
    "name": "Morning standup",
    "trigger": {"kind": "cron", "expression": "0 9 * * 1-5"},
    "script": "-- your Lua here",
    "enabled": true
  }' | jq .rule_id
```

### Run a rule manually

```bash
curl -s -X POST "$BASE/rule/1/run" \
  -H "x-api-key: $KEY" | jq '{success,output,error,duration_ms}'
```

### Get today's planner items

```bash
curl -s "$BASE/planner/day/$(date +%Y-%m-%d)" \
  -H "x-api-key: $KEY" | jq '.[].title'
```

---

## Statistics

All routes require authentication.

| Method and path | Result |
|---|---|
| GET /statistic/items?parent_id=ID | Statistic items, optionally filtered by Parent |
| GET /statistic/ITEM_ID/entries?start=&end=&limit=&offset= | Newest-first paginated entries |
| GET /statistic/ITEM_ID/daily?start=&end= | UTC daily aggregate points |
| GET /statistic/ITEM_ID/summary?start=&end= | Period count and numeric summary |
| POST /statistic/ITEM_ID/entries | Create an entry |
| PATCH /statistic/entries/ENTRY_ID | Update supplied fields |
| DELETE /statistic/entries/ENTRY_ID | Delete one entry |

Create accepts value plus optional occurred_at, related_item_id, and comment. Patch accepts those
same editable fields; null clears related_item_id or comment. All timestamps are RFC 3339. Range
start is inclusive and end is exclusive. Entry pages contain count, next_offset, and entries.
Page size defaults to 50 and is limited to 100. Empty summaries contain count 0 and null values.

---

## Worked script: create a project with tasks

The following bash script uses `curl` and `jq` to:

1. Get an API key
2. Create a "Website Redesign" project
3. Add three tasks linked to the project as children
4. Read back and print the children

```bash
#!/usr/bin/env bash
set -euo pipefail

BASE="http://localhost:8456"
USERNAME="alice"
PASSWORD="hunter2"

# 1. Get an API key
KEY=$(curl -sf -X POST "$BASE/auth/api_key" \
  -H "Content-Type: application/json" \
  -d "{\"username\":\"$USERNAME\",\"password\":\"$PASSWORD\",\"label\":\"setup-script\"}" \
  | jq -r .key)

echo "API key obtained."

# 2. Create the project item
PROJECT_ID=$(curl -sf -X POST "$BASE/item/" \
  -H "Content-Type: application/json" \
  -H "x-api-key: $KEY" \
  -d '{
    "title": "Website Redesign",
    "content": "Redesign the company website for Q3.",
    "types": ["Project"]
  }' | jq -r .item_id)

echo "Created project: id=$PROJECT_ID"

# 3. Create tasks linked to the project
TASKS=("Write new homepage copy" "Design mockups" "Set up staging environment")

for TASK_TITLE in "${TASKS[@]}"; do
  TASK_ID=$(curl -sf -X POST "$BASE/item/" \
    -H "Content-Type: application/json" \
    -H "x-api-key: $KEY" \
    -d "{
      \"title\": \"$TASK_TITLE\",
      \"content\": \"\",
      \"types\": [\"Task\"],
      \"attributes\": {\"Status\": \"Not Started\"},
      \"links\": [{\"other_item_id\": $PROJECT_ID, \"relationship\": \"parent\"}]
    }" | jq -r .item_id)
  echo "  Created task '$TASK_TITLE': id=$TASK_ID"
done

# 4. Read back and print children of the project
echo ""
echo "Children of project $PROJECT_ID:"
curl -sf "$BASE/item/children/$PROJECT_ID" \
  -H "x-api-key: $KEY" \
  | jq -r '.[] | "  - \(.item_id): \(.title)"'
```

Expected output:

```
API key obtained.
Created project: id=1
  Created task 'Write new homepage copy': id=2
  Created task 'Design mockups': id=3
  Created task 'Set up staging environment': id=4

Children of project 1:
  - 2: Write new homepage copy
  - 3: Design mockups
  - 4: Set up staging environment
```
