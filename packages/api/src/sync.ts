import { get_json, post_json } from "@websoil/engine";
import { BaseAPI } from "./common";

/** An edit that didn't land: lost to a later edit, or rejected by the hub. */
export interface SyncConflict {
    revision_id: number;
    state: "lost" | "rejected";
    /** `item`, or the row's table: `comment`, `time_block`, ... */
    table: string;
    row_id: number;
    /** The item the row is, or belongs to. */
    item_id: number | null;
    item_title: string | null;
    /** A column (`title`, `content`), `attr:<key>`, `types`, `created`, or `deleted`. */
    field: string;
    before: unknown;
    /** The value that didn't land. */
    after: unknown;
    /** What the field holds now: the value that won. */
    current: unknown;
    user: string | null;
    device: string | null;
    /** Milliseconds since the epoch. */
    edited_at: number;
}

export interface SyncReport {
    pushed: number;
    accepted: number;
    merged: number;
    lost: number;
    rejected: number;
    held: number;
    held_users: number[];
    pulled: number;
    kept_local: number;
}

export interface IdCounter {
    role: "hub" | "replica";
    next_id: number;
    end_id: number | null;
    remaining: number | null;
}

/** A replica's hub and how the last sync went. */
export interface SyncStatus {
    role: "hub" | "replica";
    configured: boolean;
    hub_url: string | null;
    /** Milliseconds since the epoch. */
    last_run: number | null;
    last_ok: number | null;
    last_error: string | null;
    last_report: SyncReport | null;
    ids_left: number | null;
    /** The local daemon's state (Z-E17-013 R14); absent on older servers. */
    version?: string;
    data_dir?: string | null;
    hub_reachable?: boolean | null;
    keys_available?: boolean | null;
    auth_failed?: boolean;
    next_sync_at?: number | null;
    backoff_secs?: number | null;
    /** Change sets not yet on the hub. */
    pending?: number;
    held_users?: number[];
    /** "Pause Sync" is on: nothing talks to the hub (Z-E17-024). */
    paused?: boolean;
    /** Hub requests since the daemon started, by kind. */
    requests?: { push: number; pull: number; lease: number; media: number; other: number };
}

export class SyncAPI extends BaseAPI {
    /** On a replica: its hub and the last sync. */
    async Status(): Promise<SyncStatus> {
        return await get_json(`${this.baseUrl}/sync/status`) as SyncStatus;
    }

    /** Lost and rejected edits in your scopes, newest first. */
    async Conflicts(limit = 200): Promise<SyncConflict[]> {
        const result = await get_json(`${this.baseUrl}/sync/conflicts?limit=${limit}`);
        return result.entries as SyncConflict[];
    }

    /** On a replica: push pending changes to the hub, then pull. */
    async Run(): Promise<SyncReport> {
        return await post_json(`${this.baseUrl}/sync/run`, {}) as SyncReport;
    }

    /** On a replica: Pause Sync. Nothing talks to the hub until resumed. */
    async Pause(): Promise<void> {
        await post_json(`${this.baseUrl}/sync/pause`, {});
    }

    /** On a replica: resume sync; it syncs at once. */
    async Resume(): Promise<void> {
        await post_json(`${this.baseUrl}/sync/resume`, {});
    }

    /** This server's role and IDs left. */
    async Counter(): Promise<IdCounter> {
        return await get_json(`${this.baseUrl}/sync/counter`) as IdCounter;
    }
}
